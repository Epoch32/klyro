use super::host::{binary_exists, read_hostname};
use super::{TaskHub, now_unix_ms};
use klyro_auth::{
    AutheliaBootstrapConfig, render_authelia_configuration, render_authelia_users_db,
    render_caddyfile, render_klyro_oidc_env,
};
use std::fs;
use std::path::Path;

pub(crate) async fn hash_authelia_secret(algorithm: &str, secret: &str) -> Result<String, String> {
    let out = tokio::process::Command::new("authelia")
        .args(["crypto", "hash", "generate", algorithm, "--password", secret])
        .output()
        .await
        .map_err(|e| format!("failed to run authelia crypto hash ({algorithm}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "authelia {algorithm} hash failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Digest:") {
            let hash = rest.trim();
            if hash.starts_with('$') {
                return Ok(hash.to_string());
            }
        }
        if line.trim().starts_with("$argon2") || line.trim().starts_with("$pbkdf2") {
            return Ok(line.trim().to_string());
        }
    }
    Err(format!(
        "could not parse {algorithm} digest from authelia output: {stdout}"
    ))
}

fn read_existing_authelia_storage_key() -> Option<String> {
    let raw = fs::read_to_string("/etc/authelia/configuration.yml").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("encryption_key:") {
            let val = rest.trim().trim_matches('\'').trim_matches('"');
            if val.len() >= 20 {
                return Some(val.to_string());
            }
        }
    }
    None
}

const CADDY_DROPIN_DIR: &str = "/etc/systemd/system/caddy.service.d";
const CADDY_DROPIN_PATH: &str = "/etc/systemd/system/caddy.service.d/klyro.conf";
const CADDY_DROPIN_CONTENT: &str = "\
# Managed by Klyro — ensure Caddy recovers automatically and loads optional Cloudflare DNS-01 env
[Service]
Restart=on-failure
RestartSec=2s
EnvironmentFile=-/etc/caddy/cloudflare.env
";

const DEFAULT_INTERNAL_OIDC_URL: &str = "http://127.0.0.1:9091/authelia";

/// Ensures `KLYRO_OIDC_INTERNAL_URL` is present when `KLYRO_OIDC_ISSUER` is configured,
/// returning `Some(updated)` if a change is needed or `None` if already present / unconfigured.
pub fn ensure_oidc_env_loopback(raw: &str) -> Option<String> {
    let has_issuer = raw
        .lines()
        .any(|l| l.trim().starts_with("KLYRO_OIDC_ISSUER="));
    let has_internal = raw
        .lines()
        .any(|l| l.trim().starts_with("KLYRO_OIDC_INTERNAL_URL="));
    if !has_issuer || has_internal {
        return None;
    }
    let mut out = raw.trim_end().to_string();
    out.push_str(&format!("\nKLYRO_OIDC_INTERNAL_URL={DEFAULT_INTERNAL_OIDC_URL}\n"));
    Some(out)
}

/// Best-effort upgrade of `/etc/klyro/oidc.env` to include loopback OIDC URL.
pub(crate) fn ensure_local_oidc_loopback() -> bool {
    let path = Path::new("/etc/klyro/oidc.env");
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Some(updated) = ensure_oidc_env_loopback(&raw) else {
        return false;
    };
    let tmp = "/etc/klyro/oidc.env.tmp";
    if fs::write(tmp, updated).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(tmp, fs::Permissions::from_mode(0o600));
        }
        return fs::rename(tmp, path).is_ok();
    }
    false
}

/// Replaces the `authentication_backend:` file block in a freshly rendered Authelia config
/// with the active LLDAP block so re-bootstrapping SSO never drops an existing LLDAP directory.
pub fn apply_lldap_backend_override(
    authelia_yaml: &str,
    lldap: &super::authelia::lldap::LldapStoredState,
) -> String {
    let quote = super::authelia::render::yaml_single_quote;
    let ldap_block = format!(
        "authentication_backend:\n  ldap:\n    implementation: 'lldap'\n    address: '{}'\n    base_dn: {}\n    user: {}\n    password: {}\n    timeout: '5s'",
        super::authelia::lldap::LLDAP_LDAP_URL,
        quote(&lldap.base_dn),
        quote(&format!("uid={},ou=people,{}", lldap.bind_username, lldap.base_dn)),
        quote(&lldap.bind_password),
    );
    let mut out = Vec::new();
    let mut skipping = false;
    let mut replaced = false;
    for line in authelia_yaml.lines() {
        let trimmed = line.trim();
        let is_top_key = !line.starts_with(' ')
            && !line.starts_with('\t')
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && trimmed != "---";
        if is_top_key {
            if trimmed == "authentication_backend:" {
                out.push(ldap_block.clone());
                skipping = true;
                replaced = true;
                continue;
            }
            skipping = false;
        }
        if !skipping {
            out.push(line.to_string());
        }
    }
    if !replaced {
        out.push(ldap_block);
    }
    let mut rendered = out.join("\n");
    rendered.push('\n');
    rendered
}

/// Ensures Debian's `caddy.service` (which omits `Restart=`) has a systemd drop-in
/// so Caddy cannot remain permanently dead after a crash (e.g. Caddy 2.6.2 reload panic).
pub(crate) async fn ensure_caddy_restart_dropin() {
    if fs::read_to_string(CADDY_DROPIN_PATH).ok().as_deref() == Some(CADDY_DROPIN_CONTENT) {
        return;
    }
    if fs::create_dir_all(CADDY_DROPIN_DIR).is_ok()
        && fs::write(CADDY_DROPIN_PATH, CADDY_DROPIN_CONTENT).is_ok()
    {
        let _ = tokio::process::Command::new("systemctl")
            .arg("daemon-reload")
            .output()
            .await;
    }
}

/// Validates `/etc/caddy/Caddyfile`, ensures the restart drop-in is installed, and
/// cleanly restarts Caddy (avoiding Debian Caddy 2.6.2's `POST /load` reload panic).
pub(crate) async fn restart_caddy_checked() -> Result<(), String> {
    ensure_caddy_restart_dropin().await;
    let val = tokio::process::Command::new("caddy")
        .args([
            "validate",
            "--config",
            "/etc/caddy/Caddyfile",
            "--adapter",
            "caddyfile",
        ])
        .output()
        .await
        .map_err(|e| format!("caddy validate failed: {e}"))?;
    if !val.status.success() {
        let stderr = String::from_utf8_lossy(&val.stderr).trim().to_string();
        return Err(format!("caddy config invalid: {stderr}"));
    }
    let _ = tokio::process::Command::new("systemctl")
        .args(["reset-failed", "caddy"])
        .output()
        .await;
    let _ = tokio::process::Command::new("systemctl")
        .args(["enable", "caddy"])
        .output()
        .await;
    let restart = tokio::process::Command::new("systemctl")
        .args(["restart", "caddy"])
        .output()
        .await
        .map_err(|e| format!("systemctl restart caddy: {e}"))?;
    if !restart.status.success() {
        let err = String::from_utf8_lossy(&restart.stderr).trim().to_string();
        return Err(format!("caddy failed to start: {err}"));
    }
    Ok(())
}

/// Renders and writes `/etc/authelia/*`, `/etc/caddy/Caddyfile`, and `/etc/klyro/oidc.env`,
/// generates the OIDC RSA signing key if missing, validates with `authelia validate-config`,
/// and enables + starts `authelia` and `caddy`.
pub async fn configure_sso_files_and_start(
    domain_or_host: &str,
    admin_username: &str,
    admin_email: &str,
    admin_password: &str,
) -> Result<String, String> {
    let mut cfg = AutheliaBootstrapConfig::for_domain(domain_or_host);
    // Preserve existing storage encryption key if an Authelia SQLite DB already exists,
    // otherwise clear any orphaned db.sqlite3 so Authelia doesn't fail its storage startup check.
    let db_path = Path::new("/var/lib/authelia/db.sqlite3");
    if db_path.exists() {
        if let Some(existing_key) = read_existing_authelia_storage_key() {
            cfg.storage_encryption_key = existing_key;
        } else {
            let _ = fs::remove_file(db_path);
            let _ = fs::remove_file("/var/lib/authelia/db.sqlite3-wal");
            let _ = fs::remove_file("/var/lib/authelia/db.sqlite3-shm");
        }
    }
    if !admin_username.trim().is_empty() {
        cfg.admin_username = admin_username.trim().to_string();
    }
    if !admin_email.trim().is_empty() {
        cfg.admin_email = admin_email.trim().to_string();
    }
    if !admin_password.is_empty() {
        cfg.admin_password_hash = hash_authelia_secret("argon2", admin_password).await?;
    }
    // Authelia v4.39+ requires hashed OIDC client secrets (PBKDF2-SHA512) for confidential clients.
    cfg.client_secret_digest = hash_authelia_secret("pbkdf2", &cfg.client_secret).await?;

    fs::create_dir_all("/etc/authelia").map_err(|e| format!("mkdir /etc/authelia: {e}"))?;
    fs::create_dir_all("/var/lib/authelia").map_err(|e| format!("mkdir /var/lib/authelia: {e}"))?;
    fs::create_dir_all("/etc/klyro").map_err(|e| format!("mkdir /etc/klyro: {e}"))?;
    fs::create_dir_all("/etc/caddy").map_err(|e| format!("mkdir /etc/caddy: {e}"))?;

    // Ensure RSA signing key exists and embed directly in configuration.yml (chmod 0600)
    // so Authelia needs zero experimental template filter flags.
    let key_path = Path::new("/etc/authelia/oidc_rsa.pem");
    if !key_path.exists() {
        let out = tokio::process::Command::new("openssl")
            .args(["genrsa", "-out", "/etc/authelia/oidc_rsa.pem", "2048"])
            .output()
            .await
            .map_err(|e| format!("openssl genrsa failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "openssl genrsa failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    let pem = fs::read_to_string(key_path)
        .map_err(|e| format!("read /etc/authelia/oidc_rsa.pem: {e}"))?;
    cfg.oidc_rsa_pem = Some(pem);

    let unit_path = Path::new("/etc/systemd/system/authelia.service");
    let unit = "[Unit]\n\
Description=Authelia OIDC & Authentication Portal (Klyro Bundled)\n\
After=network-online.target\n\
Wants=network-online.target\n\
ConditionPathExists=/etc/authelia/configuration.yml\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart=/usr/bin/authelia --config /etc/authelia/configuration.yml\n\
Restart=on-failure\n\
RestartSec=3s\n\
StateDirectory=authelia\n\
ConfigurationDirectory=authelia\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n";
    fs::write(unit_path, unit).map_err(|e| format!("write authelia.service: {e}"))?;

    let mut rendered_authelia = render_authelia_configuration(&cfg);
    if let Some(lldap_state) = super::authelia::lldap::load_lldap_state(Path::new("/var/lib/klyro"))
    {
        rendered_authelia = apply_lldap_backend_override(&rendered_authelia, &lldap_state);
    }
    fs::write("/etc/authelia/configuration.yml", rendered_authelia)
        .map_err(|e| format!("write /etc/authelia/configuration.yml: {e}"))?;
    fs::write(
        "/etc/authelia/users_database.yml",
        render_authelia_users_db(&cfg),
    )
    .map_err(|e| format!("write /etc/authelia/users_database.yml: {e}"))?;
    fs::write("/etc/caddy/Caddyfile", render_caddyfile(&cfg))
        .map_err(|e| format!("write /etc/caddy/Caddyfile: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [
            "/etc/authelia/oidc_rsa.pem",
            "/etc/authelia/configuration.yml",
            "/etc/authelia/users_database.yml",
        ] {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
        }
    }

    // Validate Authelia config before starting systemd so errors surface immediately.
    let val = tokio::process::Command::new("authelia")
        .args(["validate-config", "--config", "/etc/authelia/configuration.yml"])
        .output()
        .await
        .map_err(|e| format!("authelia validate-config failed: {e}"))?;
    if !val.status.success() {
        let stderr = String::from_utf8_lossy(&val.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&val.stdout).trim().to_string();
        return Err(format!(
            "authelia config invalid: {}",
            if !stderr.is_empty() { stderr } else { stdout }
        ));
    }

    let _ = tokio::process::Command::new("systemctl")
        .arg("daemon-reload")
        .output()
        .await;
    let _ = tokio::process::Command::new("systemctl")
        .args(["reset-failed", "authelia"])
        .output()
        .await;

    let start_auth = tokio::process::Command::new("systemctl")
        .args(["enable", "--now", "authelia"])
        .output()
        .await
        .map_err(|e| format!("systemctl enable authelia: {e}"))?;
    let restart_auth = tokio::process::Command::new("systemctl")
        .args(["restart", "authelia"])
        .output()
        .await
        .map_err(|e| format!("systemctl restart authelia: {e}"))?;
    if !start_auth.status.success() || !restart_auth.status.success() {
        let err = String::from_utf8_lossy(&restart_auth.stderr).trim().to_string();
        let err = if err.is_empty() {
            String::from_utf8_lossy(&start_auth.stderr).trim().to_string()
        } else {
            err
        };
        return Err(format!("authelia failed to start: {err}"));
    }

    if binary_exists("caddy") {
        restart_caddy_checked().await?;
    }

    // Write `/etc/klyro/oidc.env` only after Authelia and Caddy are both validated and running,
    // so a failed SSO bootstrap never leaves klyrod locked behind a broken OIDC endpoint.
    fs::write("/etc/klyro/oidc.env", render_klyro_oidc_env(&cfg))
        .map_err(|e| format!("write /etc/klyro/oidc.env: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions("/etc/klyro/oidc.env", fs::Permissions::from_mode(0o600));
    }

    Ok(cfg.klyro_public_url)
}

/// Starts, stops, or restarts a managed host appliance service via systemd.
pub async fn control_host_service(
    tasks: &TaskHub,
    service: &str,
    action: &str,
) -> Result<String, String> {
    if !matches!(service, "authelia" | "lldap" | "caddy" | "avahi-daemon" | "containerd") {
        return Err(format!(
            "unsupported service '{service}' (expected authelia, lldap, caddy, avahi-daemon, or containerd)"
        ));
    }
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(format!(
            "unsupported action '{action}' (expected start, stop, or restart)"
        ));
    }

    // If starting Authelia and its config is missing or fails validation (e.g. legacy format),
    // automatically re-bootstrap a clean v4.39-valid configuration first!
    if service == "authelia" && matches!(action, "start" | "restart") {
        let cfg_missing = !Path::new("/etc/authelia/configuration.yml").exists();
        let cfg_invalid = if cfg_missing {
            true
        } else {
            tokio::process::Command::new("authelia")
                .args(["validate-config", "--config", "/etc/authelia/configuration.yml"])
                .output()
                .await
                .map(|o| !o.status.success())
                .unwrap_or(true)
        };
        let unit_has_legacy_flag = fs::read_to_string("/etc/systemd/system/authelia.service")
            .map(|u| u.contains("--config.experimental.filters"))
            .unwrap_or(false);

        if cfg_missing || cfg_invalid || unit_has_legacy_flag {
            let host_name = read_hostname();
            let initial_pw = format!("Klyro-{}!", now_unix_ms() % 1_000_000);
            let url = configure_sso_files_and_start(&host_name, "admin", "", &initial_pw).await?;
            let msg = format!(
                "Configured & started Authelia + Caddy for {url} (initial admin password: {initial_pw})"
            );
            tasks.record_instant(
                "service.bootstrap",
                format!("Bootstrap & start {service}"),
                service,
                true,
                &msg,
            );
            tasks.notify_state_changed("host");
            return Ok(msg);
        }
    }

    if service == "lldap" && matches!(action, "start" | "restart") {
        if !Path::new("/etc/systemd/system/lldap.service").exists()
            && !Path::new("/lib/systemd/system/lldap.service").exists()
            && let Some(bin) = super::host::resolve_binary("lldap")
        {
            super::authelia::lldap::ensure_lldap_systemd_unit(&bin)?;
            let _ = tokio::process::Command::new("systemctl")
                .arg("daemon-reload")
                .output()
                .await;
        }
        if !Path::new(super::authelia::lldap::LLDAP_CONFIG_PATH).exists() {
            return Err(
                "LLDAP is installed but not initialized yet — open Settings → Identity & SSO and click 'Enable & Connect LLDAP' to configure it."
                    .into(),
            );
        }
    }

    if service == "caddy" && matches!(action, "start" | "restart") {
        ensure_caddy_restart_dropin().await;
    }

    let args: Vec<&str> = match action {
        "start" => vec!["enable", "--now", service],
        "restart" => vec!["restart", service],
        _ => vec!["stop", service],
    };

    if matches!(action, "start" | "restart") {
        let _ = tokio::process::Command::new("systemctl")
            .args(["reset-failed", service])
            .output()
            .await;
    }

    let out = tokio::process::Command::new("systemctl")
        .args(&args)
        .output()
        .await
        .map_err(|e| format!("systemctl failed: {e}"))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        tasks.record_instant(
            "service.control",
            format!("{action} {service}"),
            service,
            false,
            &err,
        );
        return Err(if err.is_empty() {
            format!("systemctl {action} {service} exited with {}", out.status)
        } else {
            err
        });
    }

    let msg = format!("Service '{service}' {action} succeeded");
    tasks.record_instant(
        "service.control",
        format!("{action} {service}"),
        service,
        true,
        &msg,
    );
    tasks.notify_state_changed("host");
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::authelia::lldap::LldapStoredState;

    #[test]
    fn appends_loopback_oidc_url_once_when_missing() {
        let env = "KLYRO_OIDC_ISSUER=https://example.com/authelia\nKLYRO_OIDC_CLIENT_ID=klyro-ui\n";
        let upgraded = ensure_oidc_env_loopback(env).expect("should append");
        assert!(upgraded.contains("KLYRO_OIDC_INTERNAL_URL=http://127.0.0.1:9091/authelia"));
        assert!(ensure_oidc_env_loopback(&upgraded).is_none());
        assert!(ensure_oidc_env_loopback("# empty\n").is_none());
    }

    #[test]
    fn preserves_lldap_backend_when_rendering_bootstrap_config() {
        let base = "---\nauthentication_backend:\n  file:\n    path: '/etc/authelia/users_database.yml'\naccess_control:\n  default_policy: one_factor\n";
        let st = LldapStoredState {
            base_dn: "dc=example,dc=com".into(),
            admin_username: "admin".into(),
            admin_password: "secret".into(),
            bind_username: "authelia_bind".into(),
            bind_password: "bindpass".into(),
        };
        let out = apply_lldap_backend_override(base, &st);
        assert!(out.contains("implementation: 'lldap'"));
        assert!(out.contains("base_dn: 'dc=example,dc=com'"));
        assert!(!out.contains("users_database.yml"));
        assert!(out.contains("access_control:"));
    }
}

