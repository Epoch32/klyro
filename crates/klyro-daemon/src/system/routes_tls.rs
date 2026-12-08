use super::routes::{PublishedRoute, validate_hostname};
use klyro_auth::is_local_domain;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const CADDY_CF_ENV_PATH: &str = "/etc/caddy/cloudflare.env";
pub const CADDY_DROPIN_PATH: &str = "/etc/systemd/system/caddy.service.d/klyro.conf";
pub const CLOUDFLARE_VAULT_PATH: &str = "caddy/cloudflare_api_token";
const CADDY_DROPIN_CONTENT: &str = "\
# Managed by Klyro — ensure Caddy recovers automatically and loads optional Cloudflare DNS-01 env
[Service]
Restart=on-failure
RestartSec=2s
EnvironmentFile=-/etc/caddy/cloudflare.env
";

/// Persisted DNS-01 TLS configuration inside `routes-config.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Dns01TlsConfig {
    #[serde(default)]
    pub provider: Option<String>, // Some("cloudflare")
    #[serde(default)]
    pub wildcard_domain: Option<String>,
    #[serde(default)]
    pub vault_path: Option<String>,
}

/// Public API status for DNS-01 / Cloudflare wildcard certificates.
#[derive(Debug, Clone, Serialize)]
pub struct Dns01TlsStatus {
    pub enabled: bool,
    pub provider: Option<String>,
    pub wildcard_domain: Option<String>,
    pub token_configured: bool,
    pub cloudflare_module_installed: bool,
    pub env_file: String,
}

impl Dns01TlsConfig {
    pub fn is_cloudflare_enabled(&self) -> bool {
        self.provider.as_deref() == Some("cloudflare")
    }

    pub fn normalized_wildcard_domain(&self) -> Option<String> {
        self.wildcard_domain
            .as_deref()
            .map(|d| d.trim().trim_start_matches("*.").to_ascii_lowercase())
            .filter(|d| !d.is_empty())
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(ref p) = self.provider
            && p != "cloudflare"
        {
            return Err(format!("unsupported DNS-01 provider '{p}' (expected 'cloudflare')"));
        }
        if let Some(ref dom) = self.wildcard_domain {
            let cleaned = dom.trim().trim_start_matches("*.");
            if !cleaned.is_empty() {
                validate_hostname(cleaned)?;
            }
        }
        Ok(())
    }

    pub fn status(&self, env_path: &Path, token_in_vault: bool) -> Dns01TlsStatus {
        let env_has_token = fs::read_to_string(env_path)
            .map(|s| s.contains("CLOUDFLARE_API_TOKEN="))
            .unwrap_or(false);
        Dns01TlsStatus {
            enabled: self.is_cloudflare_enabled(),
            provider: self.provider.clone(),
            wildcard_domain: self.normalized_wildcard_domain(),
            token_configured: token_in_vault || env_has_token,
            cloudflare_module_installed: caddy_has_cloudflare_module(),
            env_file: env_path.display().to_string(),
        }
    }
}

pub fn resolve_cf_env_path(data_dir: &Path) -> PathBuf {
    let is_root = unsafe { libc::geteuid() == 0 };
    if is_root {
        PathBuf::from(CADDY_CF_ENV_PATH)
    } else {
        data_dir.join("run").join("caddy").join("cloudflare.env")
    }
}

/// Checks `caddy list-modules` for the `dns.providers.cloudflare` plugin.
pub fn caddy_has_cloudflare_module() -> bool {
    let Ok(out) = Command::new("caddy").arg("list-modules").output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().any(|l| l.trim() == "dns.providers.cloudflare")
}

/// Writes `CLOUDFLARE_API_TOKEN=...` (`0600`) and ensures Caddy's systemd drop-in loads it.
pub fn write_cloudflare_env_file(env_path: &Path, token: Option<&str>) -> Result<(), String> {
    if let Some(parent) = env_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create caddy env dir failed: {e}"))?;
    }
    match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(tok) => {
            if tok.contains('\n') || tok.contains('\r') {
                return Err("Cloudflare API token must be a single line".into());
            }
            fs::write(env_path, format!("CLOUDFLARE_API_TOKEN={tok}\n"))
                .map_err(|e| format!("write {} failed: {e}", env_path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(env_path, fs::Permissions::from_mode(0o600));
            }
            ensure_caddy_env_dropin();
        }
        None => {
            let _ = fs::remove_file(env_path);
        }
    }
    Ok(())
}

/// Ensures `/etc/systemd/system/caddy.service.d/klyro.conf` matches [`CADDY_DROPIN_CONTENT`].
/// Returns `true` if the file was created or updated and `systemctl daemon-reload` is required.
pub(crate) fn write_caddy_dropin_if_needed() -> bool {
    let is_root = unsafe { libc::geteuid() == 0 };
    if !is_root {
        return false;
    }
    let dropin = Path::new(CADDY_DROPIN_PATH);
    if fs::read_to_string(dropin).ok().as_deref() == Some(CADDY_DROPIN_CONTENT) {
        return false;
    }
    if let Some(parent) = dropin.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    fs::write(dropin, CADDY_DROPIN_CONTENT).is_ok()
}

fn ensure_caddy_env_dropin() {
    if write_caddy_dropin_if_needed() {
        let _ = Command::new("systemctl").arg("daemon-reload").status();
    }
}

/// Returns true if `hostname` is a single-level subdomain of `wildcard_domain` (e.g. `app.example.com` for `example.com`).
pub fn matches_wildcard_domain(hostname: &str, wildcard_domain: &str) -> bool {
    let suffix = format!(".{wildcard_domain}");
    if let Some(prefix) = hostname.strip_suffix(&suffix) {
        !prefix.is_empty() && !prefix.contains('.')
    } else {
        false
    }
}

fn render_route_body(
    out: &mut String,
    r: &PublishedRoute,
    indent: &str,
    route_idx: usize,
    sleeping_workloads: &BTreeSet<String>,
) {
    out.push_str(&format!("{indent}encode zstd gzip\n"));
    out.push_str(&format!("{indent}header {{\n"));
    out.push_str(&format!("{indent}    X-Content-Type-Options \"nosniff\"\n"));
    out.push_str(&format!("{indent}    Referrer-Policy \"strict-origin-when-cross-origin\"\n"));
    out.push_str(&format!("{indent}}}\n"));

    if r.protect_sso {
        out.push_str(&format!("{indent}forward_auth 127.0.0.1:9091 {{\n"));
        out.push_str(&format!("{indent}    uri /authelia/api/authz/forward-auth\n"));
        out.push_str(&format!(
            "{indent}    copy_headers Remote-User Remote-Groups Remote-Email Remote-Name\n"
        ));
        out.push_str(&format!("{indent}}}\n"));
    }

    let is_sleeping = r.wake_on_http
        && r.workload_id
            .as_deref()
            .is_some_and(|wid| sleeping_workloads.contains(wid));

    if is_sleeping {
        let matcher = format!("@klyro_wake_{route_idx}");
        out.push_str(&format!("{indent}{matcher} not path /_klyro/wake-status\n"));
        out.push_str(&format!("{indent}rewrite {matcher} /_klyro/wake\n"));
        out.push_str(&format!("{indent}reverse_proxy 127.0.0.1:8080 {{\n"));
        out.push_str(&format!(
            "{indent}    header_up X-Klyro-Target-Host {{http.request.host}}\n"
        ));
        out.push_str(&format!("{indent}}}\n"));
        return;
    }

    let target = if r.upstream_scheme == "https" {
        format!("https://{}:{}", r.upstream_host, r.upstream_port)
    } else {
        format!("{}:{}", r.upstream_host, r.upstream_port)
    };

    out.push_str(&format!("{indent}reverse_proxy {target} {{\n"));
    out.push_str(&format!("{indent}    flush_interval -1\n"));
    if r.upstream_scheme == "https" && r.tls_insecure_skip_verify {
        out.push_str(&format!("{indent}    transport http {{\n"));
        out.push_str(&format!("{indent}        tls_insecure_skip_verify\n"));
        out.push_str(&format!("{indent}    }}\n"));
    }
    out.push_str(&format!("{indent}}}\n"));
}

/// Renders all enabled published routes, grouping matching subdomains into a single
/// `*.<wildcard_domain>` Cloudflare DNS-01 wildcard block when configured, and redirecting
/// sleeping `wake_on_http` workloads to `klyrod`'s wake proxy (`/_klyro/wake`).
pub fn render_caddy_routes_snippet_with_sleep(
    enabled: &[&PublishedRoute],
    tls: &Dns01TlsConfig,
    sleeping_workloads: &BTreeSet<String>,
) -> String {
    let mut out = String::from("# Managed by Klyro Published Routes — do not edit manually\n");
    if enabled.is_empty() {
        out.push_str("# (No active published routes)\n");
        return out;
    }

    let cf_enabled = tls.is_cloudflare_enabled();
    let wildcard_dom = if cf_enabled {
        tls.normalized_wildcard_domain()
    } else {
        None
    };

    let mut wildcard_routes: Vec<&PublishedRoute> = Vec::new();
    let mut standalone_routes: Vec<&PublishedRoute> = Vec::new();

    for &r in enabled {
        let is_internal = r.tls_internal || is_local_domain(&r.hostname);
        if let Some(ref dom) = wildcard_dom
            && !is_internal
            && matches_wildcard_domain(&r.hostname, dom)
        {
            wildcard_routes.push(r);
        } else {
            standalone_routes.push(r);
        }
    }

    let mut route_seq = 0usize;
    if let Some(ref dom) = wildcard_dom
        && !wildcard_routes.is_empty()
    {
        out.push_str(&format!("\n*.{dom} {{\n"));
        out.push_str("    tls {\n");
        out.push_str("        dns cloudflare {env.CLOUDFLARE_API_TOKEN}\n");
        out.push_str("    }\n");
        for (idx, r) in wildcard_routes.iter().enumerate() {
            let matcher = format!("@klyro_{idx}");
            out.push_str(&format!("    {matcher} host {}\n", r.hostname));
            out.push_str(&format!("    handle {matcher} {{\n"));
            render_route_body(&mut out, r, "        ", route_seq, sleeping_workloads);
            route_seq += 1;
            out.push_str("    }\n");
        }
        out.push_str("}\n");
    }

    for r in standalone_routes {
        out.push('\n');
        out.push_str(&format!("{} {{\n", r.hostname));
        if r.tls_internal || is_local_domain(&r.hostname) {
            out.push_str("    tls internal\n");
        } else if cf_enabled && wildcard_dom.is_none() {
            out.push_str("    tls {\n");
            out.push_str("        dns cloudflare {env.CLOUDFLARE_API_TOKEN}\n");
            out.push_str("    }\n");
        }
        render_route_body(&mut out, r, "    ", route_seq, sleeping_workloads);
        route_seq += 1;
        out.push_str("}\n");
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(host: &str, port: u16, internal: bool) -> PublishedRoute {
        PublishedRoute {
            hostname: host.into(),
            workload_id: None,
            upstream_host: "10.88.0.2".into(),
            upstream_port: port,
            upstream_scheme: "http".into(),
            tls_insecure_skip_verify: false,
            protect_sso: false,
            tls_internal: internal,
            enabled: true,
            wake_on_http: false,
            idle_sleep_mins: None,
            created_at_ms: 0,
        }
    }

    #[test]
    fn renders_wake_proxy_for_sleeping_wake_on_http_routes() {
        let mut r1 = route("sleepy.example.com", 3000, false);
        r1.workload_id = Some("web_vm".into());
        r1.wake_on_http = true;
        let mut r2 = route("awake.example.com", 3001, false);
        r2.workload_id = Some("other_vm".into());
        r2.wake_on_http = true;
        let mut sleeping = BTreeSet::new();
        sleeping.insert("web_vm".into());
        let tls = Dns01TlsConfig {
            provider: Some("cloudflare".into()),
            wildcard_domain: Some("example.com".into()),
            vault_path: Some(CLOUDFLARE_VAULT_PATH.into()),
        };
        let snippet = render_caddy_routes_snippet_with_sleep(&[&r1, &r2], &tls, &sleeping);
        assert!(snippet.contains("rewrite @klyro_wake_0 /_klyro/wake"));
        assert!(snippet.contains("reverse_proxy 127.0.0.1:8080"));
        assert!(snippet.contains("reverse_proxy 10.88.0.2:3001"));
    }

    #[test]
    fn renders_cloudflare_wildcard_block_and_keeps_local_routes_separate() {
        let r1 = route("media.example.com", 8096, false);
        let r2 = route("docs.example.com", 3000, false);
        let r3 = route("lab.local", 8080, true);
        let tls = Dns01TlsConfig {
            provider: Some("cloudflare".into()),
            wildcard_domain: Some("example.com".into()),
            vault_path: Some(CLOUDFLARE_VAULT_PATH.into()),
        };
        let snippet = render_caddy_routes_snippet_with_sleep(&[&r1, &r2, &r3], &tls, &BTreeSet::new());
        assert!(snippet.contains("*.example.com {"));
        assert!(snippet.contains("dns cloudflare {env.CLOUDFLARE_API_TOKEN}"));
        assert!(snippet.contains("@klyro_0 host media.example.com"));
        assert!(snippet.contains("@klyro_1 host docs.example.com"));
        assert!(snippet.contains("lab.local {\n    tls internal"));
    }
}
