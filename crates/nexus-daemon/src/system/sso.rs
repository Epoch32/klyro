use super::host::{binary_exists, read_hostname};
use super::{TaskHub, now_unix_ms};
use nexus_auth::{
    AutheliaBootstrapConfig, render_authelia_configuration, render_authelia_users_db,
    render_caddyfile, render_nexus_oidc_env,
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

/// Renders and writes `/etc/authelia/*`, `/etc/caddy/Caddyfile`, and `/etc/nexus/oidc.env`,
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
    fs::create_dir_all("/etc/nexus").map_err(|e| format!("mkdir /etc/nexus: {e}"))?;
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
Description=Authelia OIDC & Authentication Portal (Nexus Bundled)\n\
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

    fs::write(
        "/etc/authelia/configuration.yml",
        render_authelia_configuration(&cfg),
    )
    .map_err(|e| format!("write /etc/authelia/configuration.yml: {e}"))?;
    fs::write(
        "/etc/authelia/users_database.yml",
        render_authelia_users_db(&cfg),
    )
    .map_err(|e| format!("write /etc/authelia/users_database.yml: {e}"))?;
    fs::write("/etc/caddy/Caddyfile", render_caddyfile(&cfg))
        .map_err(|e| format!("write /etc/caddy/Caddyfile: {e}"))?;
    fs::write("/etc/nexus/oidc.env", render_nexus_oidc_env(&cfg))
        .map_err(|e| format!("write /etc/nexus/oidc.env: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [
            "/etc/authelia/oidc_rsa.pem",
            "/etc/authelia/configuration.yml",
            "/etc/authelia/users_database.yml",
            "/etc/nexus/oidc.env",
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
    let _ = tokio::process::Command::new("systemctl")
        .args(["restart", "authelia"])
        .output()
        .await;
    if !start_auth.status.success() {
        let err = String::from_utf8_lossy(&start_auth.stderr).trim().to_string();
        return Err(format!("authelia failed to start: {err}"));
    }

    if binary_exists("caddy") {
        let _ = tokio::process::Command::new("systemctl")
            .args(["enable", "--now", "caddy"])
            .output()
            .await;
        let _ = tokio::process::Command::new("systemctl")
            .args(["reload-or-restart", "caddy"])
            .output()
            .await;
    }

    Ok(cfg.nexus_public_url)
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
            let initial_pw = format!("Nexus-{}!", now_unix_ms() % 1_000_000);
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

