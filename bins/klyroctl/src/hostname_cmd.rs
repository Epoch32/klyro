use crate::ui;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use klyro_auth::{
    CADDY_LOCAL_CA_PATH, is_local_domain, normalize_appliance_domain, session_cookie_domain,
};
use std::fs;
use std::path::Path;

const CADDYFILE_PATH: &str = "/etc/caddy/Caddyfile";
const AUTHELIA_CFG_PATH: &str = "/etc/authelia/configuration.yml";
const OIDC_ENV_PATH: &str = "/etc/klyro/oidc.env";

#[derive(Debug, Subcommand)]
pub enum HostnameAction {
    /// Display the current OS hostname and configured Klyro/Caddy domain.
    Get,
    /// Atomically update OS hostname, Caddyfile, Authelia URLs, and klyrod OIDC config.
    Set {
        /// New hostname or FQDN (e.g. klyro.example.com or homelab).
        domain: String,
        /// Write configs without restarting authelia, caddy, or klyrod.
        #[arg(long)]
        no_restart: bool,
    },
}

pub async fn run(action: HostnameAction, json: bool) -> Result<bool> {
    match action {
        HostnameAction::Get => cmd_get(json),
        HostnameAction::Set { domain, no_restart } => cmd_set(&domain, no_restart, json).await,
    }
}

pub fn validate_hostname(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        bail!("hostname must be between 1 and 253 characters");
    }
    if trimmed.contains("://") || trimmed.contains('/') || trimmed.contains(' ') {
        bail!("enter a bare hostname or FQDN without http:// or paths (got '{raw}')");
    }
    for label in trimmed.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            bail!("invalid DNS label '{label}' in hostname '{raw}'");
        }
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn read_os_hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".into())
}

fn extract_caddy_domain(caddyfile: &str) -> Option<String> {
    for line in caddyfile.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with("import ") || t == "{" {
            continue;
        }
        if let Some(host) = t.strip_suffix('{') {
            let cleaned = host.trim();
            if !cleaned.is_empty() && !cleaned.contains(' ') {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

/// Rewrites the primary site block domain and `tls internal` directive in `/etc/caddy/Caddyfile`.
pub fn rewrite_caddyfile_domain(raw: &str, new_domain: &str) -> String {
    let want_internal_tls = is_local_domain(new_domain);
    let mut out = Vec::new();
    let mut replaced_header = false;
    let mut in_primary_block = false;
    let mut saw_tls_internal = false;

    for line in raw.lines() {
        let t = line.trim();
        if !replaced_header
            && !t.is_empty()
            && !t.starts_with('#')
            && !t.starts_with("import ")
            && t.ends_with('{')
            && !t.starts_with('{')
        {
            out.push(format!("{new_domain} {{"));
            if want_internal_tls {
                out.push("    tls internal".into());
                saw_tls_internal = true;
            }
            replaced_header = true;
            in_primary_block = true;
            continue;
        }
        if in_primary_block && t == "tls internal" {
            if want_internal_tls && !saw_tls_internal {
                out.push(line.to_string());
                saw_tls_internal = true;
            }
            continue;
        }
        if in_primary_block && line == "}" {
            in_primary_block = false;
        }
        out.push(line.to_string());
    }
    let mut rendered = out.join("\n");
    rendered.push('\n');
    rendered
}

/// Rewrites `session.cookies` domain/URLs and Klyro `redirect_uris` in `/etc/authelia/configuration.yml`.
pub fn rewrite_authelia_domain(raw: &str, new_domain: &str) -> String {
    let cookie_dom = session_cookie_domain(new_domain);
    let klyro_url = format!("https://{new_domain}");
    let authelia_url = format!("https://{new_domain}/authelia");
    let redirect = format!("https://{new_domain}/auth/callback");

    let mut out = Vec::new();
    let mut in_cookies = false;
    let mut in_klyro_client = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
            in_cookies = false;
            in_klyro_client = false;
        }
        if trimmed == "cookies:" {
            in_cookies = true;
        }
        if trimmed.contains("client_id:") {
            in_klyro_client = trimmed.contains("'klyro-ui'") || trimmed.contains("\"klyro-ui\"") || trimmed.ends_with("klyro-ui");
        }

        if in_cookies && trimmed.starts_with("- domain:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push(format!("{indent}- domain: '{cookie_dom}'"));
            continue;
        }
        if in_cookies && trimmed.starts_with("authelia_url:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push(format!("{indent}authelia_url: '{authelia_url}'"));
            continue;
        }
        if in_cookies && trimmed.starts_with("default_redirection_url:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push(format!("{indent}default_redirection_url: '{klyro_url}'"));
            continue;
        }
        if in_klyro_client && trimmed.starts_with("- 'https://") && trimmed.ends_with("/auth/callback'") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push(format!("{indent}- '{redirect}'"));
            continue;
        }
        out.push(line.to_string());
    }

    let mut rendered = out.join("\n");
    rendered.push('\n');
    rendered
}

/// Rewrites `KLYRO_OIDC_ISSUER`, `KLYRO_OIDC_REDIRECT_URI`, and `KLYRO_OIDC_CA_CERT` in `/etc/klyro/oidc.env`.
pub fn rewrite_oidc_env_domain(raw: &str, new_domain: &str) -> String {
    let want_ca = is_local_domain(new_domain);
    let mut out = Vec::new();
    let mut saw_ca = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("KLYRO_OIDC_ISSUER=") {
            out.push(format!("KLYRO_OIDC_ISSUER=https://{new_domain}/authelia"));
        } else if trimmed.starts_with("KLYRO_OIDC_REDIRECT_URI=") {
            out.push(format!("KLYRO_OIDC_REDIRECT_URI=https://{new_domain}/auth/callback"));
        } else if trimmed.starts_with("KLYRO_OIDC_CA_CERT=") {
            if want_ca {
                out.push(format!("KLYRO_OIDC_CA_CERT={CADDY_LOCAL_CA_PATH}"));
                saw_ca = true;
            }
        } else {
            out.push(line.to_string());
        }
    }
    if want_ca && !saw_ca {
        out.push(format!("KLYRO_OIDC_CA_CERT={CADDY_LOCAL_CA_PATH}"));
    }
    let mut rendered = out.join("\n");
    rendered.push('\n');
    rendered
}

fn cmd_get(json: bool) -> Result<bool> {
    let os_host = read_os_hostname();
    let caddy_domain = fs::read_to_string(CADDYFILE_PATH)
        .ok()
        .and_then(|s| extract_caddy_domain(&s));
    let (oidc_issuer, oidc_denied) = match fs::read_to_string(OIDC_ENV_PATH) {
        Ok(s) => (
            s.lines()
                .find_map(|l| l.trim().strip_prefix("KLYRO_OIDC_ISSUER=").map(str::to_string)),
            false,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => (None, true),
        Err(_) => (None, false),
    };

    if json {
        ui::print_json(&serde_json::json!({
            "os_hostname": os_host,
            "caddy_domain": caddy_domain,
            "oidc_issuer": oidc_issuer,
            "needs_sudo": oidc_denied,
        }))?;
        return Ok(true);
    }

    ui::header_line("Klyro Hostname & Domain");
    ui::print_kv(&[
        ("OS Hostname", ui::bold(&os_host)),
        (
            "Caddy Domain",
            caddy_domain.unwrap_or_else(|| ui::dim("not configured")),
        ),
        (
            "OIDC Issuer",
            oidc_issuer.unwrap_or_else(|| {
                if oidc_denied {
                    ui::warn("requires sudo")
                } else {
                    ui::dim("not configured")
                }
            }),
        ),
    ]);
    Ok(true)
}

fn write_atomic_with_mode(path: &str, content: &str, mode: u32) -> Result<()> {
    let tmp = format!("{path}.tmp");
    fs::write(&tmp, content).with_context(|| format!("failed to write {tmp} (run with sudo)"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {path}"))?;
    Ok(())
}

async fn cmd_set(raw_domain: &str, no_restart: bool, json: bool) -> Result<bool> {
    let validated = validate_hostname(raw_domain)?;
    let fqdn = normalize_appliance_domain(&validated);
    let mut updated_files: Vec<&str> = Vec::new();

    // 1. Update OS hostname
    let hc = tokio::process::Command::new("hostnamectl")
        .args(["set-hostname", &validated])
        .output()
        .await;
    if !matches!(hc, Ok(ref o) if o.status.success()) {
        fs::write("/etc/hostname", format!("{validated}\n"))
            .context("failed to update /etc/hostname (run with sudo)")?;
    }
    updated_files.push("/etc/hostname");

    // 2. Rewrite Caddyfile if present
    if Path::new(CADDYFILE_PATH).exists() {
        let raw = fs::read_to_string(CADDYFILE_PATH)?;
        let next = rewrite_caddyfile_domain(&raw, &fqdn);
        write_atomic_with_mode(CADDYFILE_PATH, &next, 0o644)?;
        updated_files.push(CADDYFILE_PATH);
    }

    // 3. Rewrite Authelia configuration if present
    if Path::new(AUTHELIA_CFG_PATH).exists() {
        let raw = fs::read_to_string(AUTHELIA_CFG_PATH)?;
        let next = rewrite_authelia_domain(&raw, &fqdn);
        write_atomic_with_mode(AUTHELIA_CFG_PATH, &next, 0o600)?;
        updated_files.push(AUTHELIA_CFG_PATH);
    }

    // 4. Rewrite OIDC env if present
    if Path::new(OIDC_ENV_PATH).exists() {
        let raw = fs::read_to_string(OIDC_ENV_PATH)?;
        let next = rewrite_oidc_env_domain(&raw, &fqdn);
        write_atomic_with_mode(OIDC_ENV_PATH, &next, 0o600)?;
        updated_files.push(OIDC_ENV_PATH);
    }

    // 5. Restart affected services cleanly
    let mut restarted: Vec<&str> = Vec::new();
    if !no_restart {
        for svc in ["authelia", "caddy", "klyrod"] {
            let active = tokio::process::Command::new("systemctl")
                .args(["is-enabled", svc])
                .output()
                .await
                .map(|o| o.status.success())
                .unwrap_or(false);
            if active {
                let res = tokio::process::Command::new("systemctl")
                    .args(["restart", svc])
                    .output()
                    .await
                    .with_context(|| format!("failed to restart {svc}"))?;
                if !res.status.success() {
                    bail!(
                        "systemctl restart {svc} failed: {}",
                        String::from_utf8_lossy(&res.stderr).trim()
                    );
                }
                restarted.push(svc);
            }
        }
    }

    if json {
        ui::print_json(&serde_json::json!({
            "hostname": validated,
            "domain": fqdn,
            "updated_files": updated_files,
            "restarted_services": restarted,
        }))?;
    } else {
        println!(
            "{} Updated hostname to {} (HTTPS domain: {})",
            ui::ok("✓"),
            ui::bold(&validated),
            ui::accent(&fqdn)
        );
        ui::print_kv(&[
            ("Updated", updated_files.join(", ")),
            (
                "Restarted",
                if restarted.is_empty() {
                    ui::dim("none")
                } else {
                    restarted.join(", ")
                },
            ),
        ]);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_auth::{
        AutheliaBootstrapConfig, render_authelia_configuration, render_caddyfile,
        render_klyro_oidc_env,
    };

    #[test]
    fn validates_hostnames_and_rejects_urls() {
        assert_eq!(validate_hostname("Klyro.Example.COM.").unwrap(), "klyro.example.com");
        assert_eq!(validate_hostname("homelab-1").unwrap(), "homelab-1");
        assert!(validate_hostname("https://klyro.example.com").is_err());
        assert!(validate_hostname("-bad.example.com").is_err());
        assert!(validate_hostname("").is_err());
    }

    #[test]
    fn rewrites_caddy_authelia_and_oidc_configs_cleanly() {
        let cfg = AutheliaBootstrapConfig::for_domain("klyro.local");
        let caddy = rewrite_caddyfile_domain(&render_caddyfile(&cfg), "app.example.com");
        assert!(caddy.contains("app.example.com {"));
        assert!(!caddy.contains("tls internal"));

        let caddy_back = rewrite_caddyfile_domain(&caddy, "box.local");
        assert!(caddy_back.contains("box.local {\n    tls internal"));

        let auth = rewrite_authelia_domain(&render_authelia_configuration(&cfg), "app.example.com");
        assert!(auth.contains("- domain: 'example.com'"));
        assert!(auth.contains("authelia_url: 'https://app.example.com/authelia'"));
        assert!(auth.contains("default_redirection_url: 'https://app.example.com'"));
        assert!(auth.contains("- 'https://app.example.com/auth/callback'"));

        let env = rewrite_oidc_env_domain(&render_klyro_oidc_env(&cfg), "app.example.com");
        assert!(env.contains("KLYRO_OIDC_ISSUER=https://app.example.com/authelia"));
        assert!(env.contains("KLYRO_OIDC_REDIRECT_URI=https://app.example.com/auth/callback"));
        assert!(env.contains("KLYRO_OIDC_INTERNAL_URL=http://127.0.0.1:9091/authelia"));
        assert!(!env.contains("KLYRO_OIDC_CA_CERT="));
    }
}
