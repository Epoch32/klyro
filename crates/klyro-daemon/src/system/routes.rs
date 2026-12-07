use super::host::{binary_exists, systemd_active};
use super::now_unix_ms;
use klyro_auth::{is_local_domain, session_cookie_domain};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::process::Command;
use tracing::{info, warn};

pub const CADDYFILE_PATH: &str = "/etc/caddy/Caddyfile";
pub const CADDY_ROUTES_FILE: &str = "/etc/caddy/conf.d/klyro-routes.caddy";
pub const CADDY_IMPORT_LINE: &str = "import /etc/caddy/conf.d/*.caddy";

/// A published HTTP/HTTPS reverse proxy route managed by Klyro & Caddy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishedRoute {
    pub hostname: String,
    #[serde(default)]
    pub workload_id: Option<String>,
    pub upstream_host: String,
    pub upstream_port: u16,
    #[serde(default = "default_scheme")]
    pub upstream_scheme: String, // "http" | "https"
    #[serde(default)]
    pub tls_insecure_skip_verify: bool,
    #[serde(default)]
    pub protect_sso: bool,
    #[serde(default)]
    pub tls_internal: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at_ms: u64,
}

fn default_scheme() -> String {
    "http".into()
}

fn default_true() -> bool {
    true
}

/// Live Caddy & Authelia publishing status surfaced by `GET /v1/routes`.
#[derive(Debug, Clone, Serialize)]
pub struct CaddyRoutesStatus {
    pub caddy_installed: bool,
    pub caddy_active: bool,
    pub authelia_active: bool,
    pub base_domain: Option<String>,
    pub custom_base_domain: Option<String>,
    pub klyro_domain: Option<String>,
    pub cookie_domain: Option<String>,
    pub cookie_domains: Vec<String>,
    pub routes_file: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RoutesConfig {
    #[serde(default)]
    default_base_domain: Option<String>,
}

#[derive(Clone)]
pub struct PublishedRoutesManager {
    store_path: PathBuf,
    config_path: PathBuf,
    caddy_routes_path: PathBuf,
    caddyfile_path: PathBuf,
    routes: Arc<RwLock<BTreeMap<String, PublishedRoute>>>,
    config: Arc<RwLock<RoutesConfig>>,
    last_error: Arc<RwLock<Option<String>>>,
}

impl PublishedRoutesManager {
    pub fn new(data_dir: &Path) -> Self {
        let store_path = data_dir.join("routes.json");
        let config_path = data_dir.join("routes-config.json");
        let is_root = unsafe { libc::geteuid() == 0 };
        let caddy_routes_path = if is_root {
            PathBuf::from(CADDY_ROUTES_FILE)
        } else {
            data_dir.join("run").join("caddy").join("klyro-routes.caddy")
        };
        let loaded = fs::read_to_string(&store_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, PublishedRoute>>(&s).ok())
            .unwrap_or_default();
        let cfg = fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str::<RoutesConfig>(&s).ok())
            .unwrap_or_default();

        Self {
            store_path,
            config_path,
            caddy_routes_path,
            caddyfile_path: PathBuf::from(CADDYFILE_PATH),
            routes: Arc::new(RwLock::new(loaded)),
            config: Arc::new(RwLock::new(cfg)),
            last_error: Arc::new(RwLock::new(None)),
        }
    }

    pub fn default_base_domain(&self) -> Option<String> {
        self.config
            .read()
            .expect("routes config read")
            .default_base_domain
            .clone()
    }

    /// Sets or clears the custom default base domain used to suggest workload route hostnames.
    pub fn set_default_base_domain(&self, raw: Option<String>) -> Result<Option<String>, String> {
        let cleaned = match raw {
            Some(s) if !s.trim().is_empty() => Some(validate_hostname(&s)?),
            _ => None,
        };
        let next = RoutesConfig {
            default_base_domain: cleaned.clone(),
        };
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        let tmp = self.config_path.with_extension("json.part");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.config_path).map_err(|e| e.to_string())?;
        *self.config.write().expect("routes config lock") = next;
        Ok(cleaned)
    }

    pub fn list(&self) -> Vec<PublishedRoute> {
        self.routes
            .read()
            .expect("routes lock")
            .values()
            .cloned()
            .collect()
    }

    pub fn get(&self, hostname: &str) -> Option<PublishedRoute> {
        let key = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
        self.routes.read().expect("routes lock").get(&key).cloned()
    }

    /// Validates, persists, and syncs a published route to Caddy.
    pub async fn upsert(&self, mut route: PublishedRoute) -> Result<PublishedRoute, String> {
        route.hostname = validate_hostname(&route.hostname)?;
        route.upstream_host = validate_upstream_host(&route.upstream_host)?;
        if route.upstream_port == 0 {
            return Err("upstream port must be between 1 and 65535".into());
        }
        route.upstream_scheme = match route.upstream_scheme.trim().to_ascii_lowercase().as_str() {
            "https" => "https".into(),
            _ => "http".into(),
        };
        if let Some(ref wid) = route.workload_id
            && wid.trim().is_empty()
        {
            route.workload_id = None;
        }
        if route.created_at_ms == 0 {
            route.created_at_ms = self
                .get(&route.hostname)
                .map(|r| r.created_at_ms)
                .unwrap_or_else(now_unix_ms);
        }

        let prev = self.routes.read().expect("routes lock").clone();
        let mut next = prev.clone();
        next.insert(route.hostname.clone(), route.clone());
        self.save_map(&next)?;

        if let Err(err) = self.apply_to_caddy().await {
            // Roll back stored routes if Caddy validation rejected the snippet.
            let _ = self.save_map(&prev);
            let _ = self.apply_to_caddy().await;
            return Err(err);
        }

        Ok(route)
    }

    /// Deletes a route by hostname and reloads Caddy.
    pub async fn remove(&self, hostname: &str) -> Result<bool, String> {
        let key = hostname.trim().trim_end_matches('.').to_ascii_lowercase();
        let mut next = self.routes.read().expect("routes lock").clone();
        let existed = next.remove(&key).is_some();
        if !existed {
            return Ok(false);
        }
        self.save_map(&next)?;
        self.apply_to_caddy().await?;
        Ok(true)
    }

    fn save_map(&self, next: &BTreeMap<String, PublishedRoute>) -> Result<(), String> {
        if let Some(parent) = self.store_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(next).map_err(|e| e.to_string())?;
        let tmp = self.store_path.with_extension("json.part");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.store_path).map_err(|e| e.to_string())?;
        *self.routes.write().expect("routes lock") = next.clone();
        Ok(())
    }

    /// Renders the managed Caddyfile snippet containing all enabled published routes.
    pub fn render_caddy_snippet(&self) -> String {
        let map = self.routes.read().expect("routes lock");
        let mut out = String::from("# Managed by Klyro Published Routes — do not edit manually\n");
        let enabled: Vec<&PublishedRoute> = map.values().filter(|r| r.enabled).collect();
        if enabled.is_empty() {
            out.push_str("# (No active published routes)\n");
            return out;
        }

        for r in enabled {
            out.push('\n');
            out.push_str(&format!("{} {{\n", r.hostname));
            if r.tls_internal || is_local_domain(&r.hostname) {
                out.push_str("    tls internal\n");
            }
            out.push_str("    encode zstd gzip\n");
            out.push_str("    header {\n");
            out.push_str("        X-Content-Type-Options \"nosniff\"\n");
            out.push_str("        Referrer-Policy \"strict-origin-when-cross-origin\"\n");
            out.push_str("    }\n");

            if r.protect_sso {
                out.push_str("    forward_auth 127.0.0.1:9091 {\n");
                out.push_str("        uri /authelia/api/authz/forward-auth\n");
                out.push_str(
                    "        copy_headers Remote-User Remote-Groups Remote-Email Remote-Name\n",
                );
                out.push_str("    }\n");
            }

            let target = if r.upstream_scheme == "https" {
                format!("https://{}:{}", r.upstream_host, r.upstream_port)
            } else {
                format!("{}:{}", r.upstream_host, r.upstream_port)
            };

            out.push_str(&format!("    reverse_proxy {target} {{\n"));
            out.push_str("        flush_interval -1\n");
            if r.upstream_scheme == "https" && r.tls_insecure_skip_verify {
                out.push_str("        transport http {\n");
                out.push_str("            tls_insecure_skip_verify\n");
                out.push_str("        }\n");
            }
            out.push_str("    }\n");
            out.push_str("}\n");
        }
        out
    }

    /// Writes `klyro-routes.caddy`, ensures `/etc/caddy/Caddyfile` imports it, validates
    /// via `caddy validate`, and triggers a zero-downtime `caddy reload`.
    pub async fn apply_to_caddy(&self) -> Result<(), String> {
        let snippet = self.render_caddy_snippet();
        if let Some(parent) = self.caddy_routes_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create caddy conf.d failed: {e}"))?;
        }
        let prev_snippet = fs::read_to_string(&self.caddy_routes_path).ok();
        fs::write(&self.caddy_routes_path, &snippet)
            .map_err(|e| format!("write {} failed: {e}", self.caddy_routes_path.display()))?;

        // Non-root or hosts without Caddy installed still persist & render cleanly.
        let is_root = unsafe { libc::geteuid() == 0 };
        if !is_root || !binary_exists("caddy") || !self.caddyfile_path.exists() {
            self.set_error(None);
            return Ok(());
        }

        // Ensure `/etc/caddy/Caddyfile` includes `import /etc/caddy/conf.d/*.caddy`.
        if let Ok(main_cf) = fs::read_to_string(&self.caddyfile_path)
            && !main_cf.contains(CADDY_IMPORT_LINE)
            && !main_cf.contains("/etc/caddy/conf.d")
        {
            let updated = format!("{}\n\n{CADDY_IMPORT_LINE}\n", main_cf.trim_end());
            fs::write(&self.caddyfile_path, updated)
                .map_err(|e| format!("failed to add import line to Caddyfile: {e}"))?;
        }

        // Validate complete Caddy config before reloading.
        let validate = Command::new("caddy")
            .args([
                "validate",
                "--config",
                CADDYFILE_PATH,
                "--adapter",
                "caddyfile",
            ])
            .output()
            .await
            .map_err(|e| format!("failed to execute caddy validate: {e}"))?;

        if !validate.status.success() {
            let err_msg = format!(
                "caddy validate failed: {}",
                String::from_utf8_lossy(&validate.stderr).trim()
            );
            // Restore previous snippet on validation failure so Caddy stays healthy.
            if let Some(old) = prev_snippet {
                let _ = fs::write(&self.caddy_routes_path, old);
            }
            self.set_error(Some(err_msg.clone()));
            return Err(err_msg);
        }

        // Ensure Caddy auto-restarts on crash, then try zero-downtime reload.
        // Debian's Caddy 2.6.2 can panic on `caddy reload`, killing the process;
        // verify Caddy is still active afterward and fall back to `systemctl restart`.
        super::sso::ensure_caddy_restart_dropin().await;
        let reload = Command::new("caddy")
            .args([
                "reload",
                "--config",
                CADDYFILE_PATH,
                "--adapter",
                "caddyfile",
                "--force",
            ])
            .output()
            .await;

        let reloaded = matches!(reload, Ok(ref out) if out.status.success())
            && systemd_active("caddy").as_deref() == Some("active");
        if !reloaded {
            let _ = Command::new("systemctl")
                .args(["reset-failed", "caddy"])
                .output()
                .await;
            let sys = Command::new("systemctl")
                .args(["restart", "caddy"])
                .output()
                .await;
            match sys {
                Ok(out) if out.status.success() => {}
                Ok(out) => {
                    let msg = format!(
                        "caddy restart failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                    warn!("{msg}");
                    self.set_error(Some(msg.clone()));
                    return Err(msg);
                }
                Err(e) => {
                    let msg = format!("caddy restart failed: {e}");
                    warn!("{msg}");
                    self.set_error(Some(msg.clone()));
                    return Err(msg);
                }
            }
        }

        info!("Reloaded Caddy with {} published route(s)", self.list().len());
        self.set_error(None);
        Ok(())
    }

    pub fn status(&self) -> CaddyRoutesStatus {
        let caddy_installed = binary_exists("caddy");
        let caddy_active = systemd_active("caddy").as_deref() == Some("active");
        let authelia_active = systemd_active("authelia").as_deref() == Some("active");
        let (detected_base, klyro_domain, cookie_domains) = detect_host_domains();
        let custom_base_domain = self
            .config
            .read()
            .expect("routes config lock")
            .default_base_domain
            .clone();
        let base_domain = custom_base_domain.clone().or(detected_base);
        let cookie_domain = cookie_domains.first().cloned();
        let last_error = self.last_error.read().expect("routes error lock").clone();

        CaddyRoutesStatus {
            caddy_installed,
            caddy_active,
            authelia_active,
            base_domain,
            custom_base_domain,
            klyro_domain,
            cookie_domain,
            cookie_domains,
            routes_file: self.caddy_routes_path.display().to_string(),
            last_error,
        }
    }

    fn set_error(&self, err: Option<String>) {
        *self.last_error.write().expect("routes error lock") = err;
    }
}

/// Reads the appliance's base domain from `/etc/klyro/oidc.env` and all active
/// Authelia `session.cookies[].domain` entries from `/etc/authelia/configuration.yml`.
fn detect_host_domains() -> (Option<String>, Option<String>, Vec<String>) {
    let mut base_domain: Option<String> = None;
    let mut klyro_domain: Option<String> = None;

    if let Ok(oidc_env) = fs::read_to_string("/etc/klyro/oidc.env") {
        for line in oidc_env.lines() {
            if let Some(url) = line.trim().strip_prefix("KLYRO_OIDC_ISSUER=") {
                let host = url
                    .trim()
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if !host.is_empty() {
                    klyro_domain = Some(host.clone());
                    base_domain = Some(session_cookie_domain(&host));
                    break;
                }
            }
        }
    }

    let mut cookie_domains: Vec<String> = Vec::new();
    if let Ok(yml) = fs::read_to_string("/etc/authelia/configuration.yml") {
        let mut in_cookies = false;
        for line in yml.lines() {
            let trimmed = line.trim();
            if trimmed == "cookies:" {
                in_cookies = true;
                continue;
            }
            // Stop once we exit the `session:` block back to a top-level YAML key.
            if in_cookies
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.is_empty()
                && !trimmed.starts_with('#')
            {
                break;
            }
            if in_cookies && trimmed.starts_with("- domain:") {
                let val = trimmed
                    .trim_start_matches("- domain:")
                    .trim()
                    .trim_matches('\'')
                    .trim_matches('"')
                    .to_ascii_lowercase();
                if !val.is_empty() && !cookie_domains.contains(&val) {
                    if base_domain.is_none() {
                        base_domain = Some(session_cookie_domain(&val));
                    }
                    cookie_domains.push(val);
                }
            }
        }
    }

    (base_domain, klyro_domain, cookie_domains)
}

pub fn validate_hostname(raw: &str) -> Result<String, String> {
    let clean = raw
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty() || clean.len() > 253 || !clean.contains('.') {
        return Err("hostname must be a valid domain (e.g. app.example.com or app.local)".into());
    }
    let valid = clean.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !valid {
        return Err(format!("invalid hostname '{raw}'"));
    }
    Ok(clean)
}

pub fn validate_upstream_host(raw: &str) -> Result<String, String> {
    let clean = raw
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    if clean.is_empty() || clean.len() > 253 {
        return Err("upstream host is required (e.g. 10.88.0.2 or web.vm.klyro)".into());
    }
    let safe = clean
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
    if !safe {
        return Err(format!("invalid upstream host '{raw}'"));
    }
    Ok(clean.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_caddy_routes_with_authelia_forward_auth_and_tls() {
        let dir = std::env::temp_dir().join(format!("klyro-routes-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mgr = PublishedRoutesManager::new(&dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            mgr.upsert(PublishedRoute {
                hostname: "jellyfin.example.com".into(),
                workload_id: Some("media_vm".into()),
                upstream_host: "10.88.0.2".into(),
                upstream_port: 8096,
                upstream_scheme: "http".into(),
                tls_insecure_skip_verify: false,
                protect_sso: true,
                tls_internal: false,
                enabled: true,
                created_at_ms: 0,
            })
            .await
            .unwrap();

            mgr.upsert(PublishedRoute {
                hostname: "proxmox-old.local".into(),
                workload_id: None,
                upstream_host: "192.168.1.20".into(),
                upstream_port: 8006,
                upstream_scheme: "https".into(),
                tls_insecure_skip_verify: true,
                protect_sso: false,
                tls_internal: true,
                enabled: true,
                created_at_ms: 0,
            })
            .await
            .unwrap();
        });

        let snippet = mgr.render_caddy_snippet();
        assert!(snippet.contains("jellyfin.example.com {"));
        assert!(snippet.contains("forward_auth 127.0.0.1:9091"));
        assert!(snippet.contains("uri /authelia/api/authz/forward-auth"));
        assert!(snippet.contains("reverse_proxy 10.88.0.2:8096"));
        assert!(snippet.contains("proxmox-old.local {"));
        assert!(snippet.contains("tls internal"));
        assert!(snippet.contains("tls_insecure_skip_verify"));

        let _ = fs::remove_dir_all(&dir);
    }
}
