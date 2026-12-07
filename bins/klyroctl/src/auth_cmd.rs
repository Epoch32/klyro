use crate::ui;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::IsTerminal;
use std::path::Path;

const OIDC_ENV_PATH: &str = "/etc/klyro/oidc.env";
const AUTHELIA_CFG_PATH: &str = "/etc/authelia/configuration.yml";
const AUTHELIA_USERS_PATH: &str = "/etc/authelia/users_database.yml";

#[derive(Debug, Subcommand)]
pub enum AuthAction {
    /// Inspect local SSO / Authelia / Caddy status and auth mode.
    Status,
    /// Reset (or create) an Authelia file-backend user's Argon2 password.
    ResetPassword {
        /// Username in /etc/authelia/users_database.yml (e.g. admin).
        username: String,
        /// New password (prompted interactively with masking if omitted).
        #[arg(long)]
        password: Option<String>,
        /// Create the user in klyro-admins if it does not already exist.
        #[arg(long)]
        create: bool,
        /// Skip restarting authelia.service after writing the file.
        #[arg(long)]
        no_restart: bool,
    },
}

#[derive(Debug, Serialize)]
struct AuthStatusReport {
    mode: String,
    oidc_env_present: bool,
    issuer: Option<String>,
    internal_url: Option<String>,
    redirect_uri: Option<String>,
    authelia_backend: String,
    authelia_service: String,
    caddy_service: String,
    klyrod_service: String,
}

pub async fn run(action: AuthAction, json: bool) -> Result<bool> {
    match action {
        AuthAction::Status => cmd_status(json).await,
        AuthAction::ResetPassword {
            username,
            password,
            create,
            no_restart,
        } => cmd_reset_password(&username, password, create, no_restart, json).await,
    }
}

async fn systemd_state(unit: &str) -> String {
    tokio::process::Command::new("systemctl")
        .args(["is-active", unit])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

pub fn parse_env_file(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

pub fn detect_authelia_backend(cfg_yaml: &str) -> &'static str {
    let mut in_auth = false;
    for line in cfg_yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            in_auth = trimmed == "authentication_backend:";
            continue;
        }
        if in_auth {
            if trimmed.starts_with("ldap:") {
                return "ldap (LLDAP)";
            }
            if trimmed.starts_with("file:") {
                return "file (users_database.yml)";
            }
        }
    }
    "unknown"
}

async fn cmd_status(json: bool) -> Result<bool> {
    let env_raw = fs::read_to_string(OIDC_ENV_PATH).ok();
    let env_map = env_raw.as_deref().map(parse_env_file).unwrap_or_default();
    let cfg_raw = fs::read_to_string(AUTHELIA_CFG_PATH).ok();
    let backend = cfg_raw
        .as_deref()
        .map(detect_authelia_backend)
        .unwrap_or("not configured");

    let (authelia_svc, caddy_svc, klyrod_svc) = tokio::join!(
        systemd_state("authelia"),
        systemd_state("caddy"),
        systemd_state("klyrod")
    );

    let oidc_present = env_map.contains_key("KLYRO_OIDC_ISSUER");
    let report = AuthStatusReport {
        mode: if oidc_present {
            "oidc".into()
        } else {
            "local_bootstrap".into()
        },
        oidc_env_present: oidc_present,
        issuer: env_map.get("KLYRO_OIDC_ISSUER").cloned(),
        internal_url: env_map.get("KLYRO_OIDC_INTERNAL_URL").cloned(),
        redirect_uri: env_map.get("KLYRO_OIDC_REDIRECT_URI").cloned(),
        authelia_backend: backend.into(),
        authelia_service: authelia_svc.clone(),
        caddy_service: caddy_svc.clone(),
        klyrod_service: klyrod_svc.clone(),
    };

    if json {
        ui::print_json(&report)?;
        return Ok(true);
    }

    ui::header_line("Klyro Authentication & SSO");
    ui::print_kv(&[
        (
            "Mode",
            if oidc_present {
                ui::state_badge("active") + "  (Authelia OIDC enforced)"
            } else {
                ui::state_badge("bootstrap") + "  (loopback 127.0.0.1:8080 admin)"
            },
        ),
        (
            "OIDC Issuer",
            report.issuer.clone().unwrap_or_else(|| ui::dim("not configured")),
        ),
        (
            "Internal OIDC",
            report
                .internal_url
                .clone()
                .unwrap_or_else(|| ui::dim("none (uses public issuer)")),
        ),
        ("Auth Backend", report.authelia_backend.clone()),
        ("authelia.service", ui::state_badge(&authelia_svc)),
        ("caddy.service", ui::state_badge(&caddy_svc)),
        ("klyrod.service", ui::state_badge(&klyrod_svc)),
    ]);
    Ok(true)
}

async fn hash_argon2(password: &str) -> Result<String> {
    let out = tokio::process::Command::new("authelia")
        .args(["crypto", "hash", "generate", "argon2", "--password", password])
        .output()
        .await
        .context("failed to execute `authelia` binary — is Authelia installed?")?;
    if !out.status.success() {
        bail!(
            "authelia crypto hash failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Digest:") {
            let digest = rest.trim();
            if digest.starts_with('$') {
                return Ok(digest.to_string());
            }
        }
        if line.trim().starts_with("$argon2") {
            return Ok(line.trim().to_string());
        }
    }
    bail!("could not parse Argon2 digest from authelia output")
}

/// Pure function updating `users.<username>.password` in `/etc/authelia/users_database.yml`.
pub fn update_users_db_password(
    yaml: &str,
    username: &str,
    digest: &str,
    create_if_missing: bool,
) -> Result<String> {
    let user = username.trim();
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        bail!("invalid username '{username}'");
    }

    let mut out = Vec::new();
    let mut in_users = false;
    let mut in_target = false;
    let mut found_user = false;
    let mut replaced_pw = false;
    let target_header = format!("  {user}:");

    for line in yaml.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() && !trimmed.starts_with('#') {
            if in_target && !replaced_pw {
                out.push(format!("    password: '{digest}'"));
                replaced_pw = true;
            }
            in_users = trimmed == "users:";
            in_target = false;
            out.push(line.to_string());
            continue;
        }
        if in_users && line.starts_with("  ") && !line.starts_with("   ") && trimmed.ends_with(':') {
            if in_target && !replaced_pw {
                out.push(format!("    password: '{digest}'"));
                replaced_pw = true;
            }
            in_target = line.trim_end() == target_header;
            if in_target {
                found_user = true;
            }
            out.push(line.to_string());
            continue;
        }
        if in_target && trimmed.starts_with("password:") {
            out.push(format!("    password: '{digest}'"));
            replaced_pw = true;
            continue;
        }
        out.push(line.to_string());
    }

    if in_target && !replaced_pw {
        out.push(format!("    password: '{digest}'"));
    }

    if !found_user {
        if !create_if_missing {
            bail!(
                "user '{user}' not found in {AUTHELIA_USERS_PATH} (pass --create to add them as klyro-admins)"
            );
        }
        if !yaml.lines().any(|l| l.trim() == "users:") {
            if out.is_empty() {
                out.push("---".into());
            }
            out.push("users:".into());
        }
        out.push(format!("  {user}:"));
        out.push("    disabled: false".into());
        out.push(format!("    displayname: '{user}'"));
        out.push(format!("    password: '{digest}'"));
        out.push(format!("    email: '{user}@localhost'"));
        out.push("    groups:".into());
        out.push("      - 'klyro-admins'".into());
    }

    let mut rendered = out.join("\n");
    rendered.push('\n');
    Ok(rendered)
}

async fn cmd_reset_password(
    username: &str,
    password_arg: Option<String>,
    create: bool,
    no_restart: bool,
    json: bool,
) -> Result<bool> {
    if let Ok(cfg_raw) = fs::read_to_string(AUTHELIA_CFG_PATH)
        && detect_authelia_backend(&cfg_raw).starts_with("ldap")
    {
        bail!(
            "Authelia is using LLDAP (not users_database.yml). Reset passwords via Settings → Identity & SSO or update LLDAP directly."
        );
    }

    let interactive = !json && password_arg.is_none() && std::io::stdin().is_terminal();
    let password = if let Some(pw) = password_arg {
        pw
    } else if interactive {
        cliclack::intro(format!("Reset Authelia password for '{username}'"))?;
        let pw1: String = cliclack::password("New password (8+ characters)")
            .validate(|input: &String| {
                if input.len() < 8 {
                    Err("Password must be at least 8 characters")
                } else {
                    Ok(())
                }
            })
            .interact()?;
        let pw2: String = cliclack::password("Confirm new password").interact()?;
        if pw1 != pw2 {
            cliclack::outro_cancel("Passwords did not match")?;
            return Ok(false);
        }
        pw1
    } else {
        bail!("--password is required when stdin is not an interactive terminal");
    };

    if password.len() < 8 {
        bail!("password must be at least 8 characters");
    }

    let spinner = if interactive {
        let sp = cliclack::spinner();
        sp.start("Hashing Argon2id password with Authelia...");
        Some(sp)
    } else {
        None
    };

    let digest = hash_argon2(&password).await?;
    let existing = if Path::new(AUTHELIA_USERS_PATH).exists() {
        fs::read_to_string(AUTHELIA_USERS_PATH)
            .with_context(|| format!("failed to read {AUTHELIA_USERS_PATH} (run with sudo)"))?
    } else if create {
        "---\nusers:\n".to_string()
    } else {
        bail!("{AUTHELIA_USERS_PATH} does not exist (run with --create or configure SSO first)");
    };

    let updated = update_users_db_password(&existing, username, &digest, create)?;
    let tmp = format!("{AUTHELIA_USERS_PATH}.tmp");
    fs::write(&tmp, &updated)
        .with_context(|| format!("failed to write {tmp} (run with sudo)"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, AUTHELIA_USERS_PATH)
        .with_context(|| format!("failed to replace {AUTHELIA_USERS_PATH}"))?;

    let mut restarted = false;
    if !no_restart {
        if let Some(ref sp) = spinner {
            sp.set_message("Restarting authelia.service...");
        }
        let out = tokio::process::Command::new("systemctl")
            .args(["restart", "authelia"])
            .output()
            .await
            .context("failed to restart authelia.service")?;
        if !out.status.success() {
            bail!(
                "systemctl restart authelia failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        restarted = true;
    }

    if let Some(sp) = spinner {
        sp.stop(format!("Updated password for '{username}'"));
        cliclack::outro("Done — sign in with your new Authelia password.")?;
    } else if json {
        ui::print_json(&serde_json::json!({
            "username": username,
            "updated": true,
            "restarted_authelia": restarted,
        }))?;
    } else {
        println!(
            "{} Updated password for '{}'{}",
            ui::ok("✓"),
            ui::bold(username),
            if restarted { " and restarted authelia" } else { "" }
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_USERS: &str = "\
---
users:
  admin:
    disabled: false
    displayname: 'Klyro Administrator'
    password: '$argon2id$old-hash'
    email: 'admin@example.com'
    groups:
      - 'klyro-admins'
  alice:
    disabled: false
    password: '$argon2id$alice-hash'
    groups:
      - 'klyro-viewers'
";

    #[test]
    fn updates_existing_user_without_touching_peers() {
        let out = update_users_db_password(SAMPLE_USERS, "admin", "$argon2id$new-hash", false)
            .expect("update");
        assert!(out.contains("password: '$argon2id$new-hash'"));
        assert!(!out.contains("$argon2id$old-hash"));
        assert!(out.contains("password: '$argon2id$alice-hash'"));
    }

    #[test]
    fn rejects_missing_user_unless_create_flag_set() {
        assert!(update_users_db_password(SAMPLE_USERS, "bob", "$argon2id$bob", false).is_err());
        let created =
            update_users_db_password(SAMPLE_USERS, "bob", "$argon2id$bob", true).expect("create");
        assert!(created.contains("  bob:\n"));
        assert!(created.contains("    password: '$argon2id$bob'"));
        assert!(created.contains("      - 'klyro-admins'"));
    }

    #[test]
    fn detects_authelia_backend_modes() {
        assert_eq!(
            detect_authelia_backend("authentication_backend:\n  file:\n    path: /x\n"),
            "file (users_database.yml)"
        );
        assert_eq!(
            detect_authelia_backend("authentication_backend:\n  ldap:\n    address: x\n"),
            "ldap (LLDAP)"
        );
    }
}
