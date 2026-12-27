use crate::ui;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use klyro_auth::{NativeUserStore, Role};
use serde::Serialize;
use std::io::{ErrorKind, IsTerminal};
use std::path::{Path, PathBuf};

const DEFAULT_DATA_DIR: &str = "/var/lib/klyro";

#[derive(Debug, Subcommand)]
pub enum AuthAction {
    /// Inspect native auth status, user counts, and klyrod service state.
    Status {
        #[arg(long, default_value = DEFAULT_DATA_DIR)]
        data_dir: PathBuf,
    },
    /// List native user accounts.
    #[command(visible_alias = "users")]
    List {
        #[arg(long, default_value = DEFAULT_DATA_DIR)]
        data_dir: PathBuf,
    },
    /// Create a native user account (prompts securely for password if omitted).
    CreateUser {
        username: String,
        #[arg(long, default_value = "")]
        display_name: String,
        /// Role: admin, operator, or viewer.
        #[arg(long, default_value = "admin")]
        role: String,
        /// Password (prompted interactively with masking if omitted).
        #[arg(long)]
        password: Option<String>,
        #[arg(long, default_value = DEFAULT_DATA_DIR)]
        data_dir: PathBuf,
        /// Skip restarting klyrod.service after updating /var/lib/klyro/auth/users.json.
        #[arg(long)]
        no_restart: bool,
    },
    /// Reset a native user's password (or create the user with --create).
    ResetPassword {
        username: String,
        /// New password (prompted interactively with masking if omitted).
        #[arg(long)]
        password: Option<String>,
        /// Create the user if it does not already exist.
        #[arg(long)]
        create: bool,
        /// Role to assign when --create is used (admin, operator, or viewer).
        #[arg(long, default_value = "admin")]
        role: String,
        #[arg(long, default_value = DEFAULT_DATA_DIR)]
        data_dir: PathBuf,
        /// Skip restarting klyrod.service after updating /var/lib/klyro/auth/users.json.
        #[arg(long)]
        no_restart: bool,
    },
    /// Delete a native user account (cannot delete the last remaining user).
    DeleteUser {
        username: String,
        #[arg(long, default_value = DEFAULT_DATA_DIR)]
        data_dir: PathBuf,
        /// Skip restarting klyrod.service after updating /var/lib/klyro/auth/users.json.
        #[arg(long)]
        no_restart: bool,
    },
}

#[derive(Debug, Serialize)]
struct AuthStatusReport {
    mode: String,
    users_file: String,
    users_count: usize,
    admins: usize,
    operators: usize,
    viewers: usize,
    klyrod_service: String,
    needs_sudo: bool,
}

fn parse_role(raw: &str) -> Result<Role> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "admin" => Ok(Role::Admin),
        "operator" => Ok(Role::Operator),
        "viewer" => Ok(Role::Viewer),
        other => bail!("invalid role '{other}' (expected admin, operator, or viewer)"),
    }
}

fn resolve_password(prompt: &str, supplied: Option<String>, json: bool) -> Result<String> {
    let pw = if let Some(p) = supplied {
        p
    } else if !json && std::io::stdin().is_terminal() {
        cliclack::password(prompt).interact()?
    } else {
        bail!("--password is required when stdin is not interactive");
    };
    if pw.len() < 8 {
        bail!("password must be at least 8 characters");
    }
    Ok(pw)
}

fn service_state(unit: &str) -> String {
    match std::process::Command::new("systemctl")
        .args(["is-active", unit])
        .output()
    {
        Ok(out) => {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.is_empty() { "unknown".into() } else { s }
        }
        Err(_) => "unknown".into(),
    }
}

fn maybe_restart_klyrod(data_dir: &Path, no_restart: bool, json: bool) {
    if no_restart || data_dir != Path::new(DEFAULT_DATA_DIR) {
        return;
    }
    if !Path::new("/run/systemd/system").is_dir() {
        return;
    }
    let ok = std::process::Command::new("systemctl")
        .args(["try-restart", "klyrod.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !json {
        if ok {
            println!("{} Restarted klyrod.service to reload users.", ui::ok("✓"));
        } else {
            println!(
                "{} Could not restart klyrod.service — run `sudo systemctl restart klyrod` to apply immediately.",
                ui::warn("!")
            );
        }
    }
}

fn users_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("auth").join("users.json")
}

fn check_readable(data_dir: &Path) -> bool {
    let p = users_file_path(data_dir);
    match std::fs::read_to_string(&p) {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => false,
        Err(_) => true,
    }
}

fn ensure_writable_error(data_dir: &Path, err: impl std::fmt::Display) -> anyhow::Error {
    let msg = err.to_string();
    if msg.contains("Permission denied") {
        anyhow::anyhow!(
            "permission denied updating {} — re-run with sudo",
            users_file_path(data_dir).display()
        )
    } else {
        anyhow::anyhow!("{msg}")
    }
}

fn build_status(data_dir: &Path) -> AuthStatusReport {
    let readable = check_readable(data_dir);
    let users = if readable {
        NativeUserStore::open(data_dir).list()
    } else {
        Vec::new()
    };
    let admins = users.iter().filter(|u| u.role == Role::Admin).count();
    let operators = users.iter().filter(|u| u.role == Role::Operator).count();
    let viewers = users.iter().filter(|u| u.role == Role::Viewer).count();
    let mode = if !readable {
        "unknown (needs sudo)"
    } else if users.is_empty() {
        "bootstrap (no users yet)"
    } else {
        "native"
    };
    AuthStatusReport {
        mode: mode.into(),
        users_file: users_file_path(data_dir).display().to_string(),
        users_count: users.len(),
        admins,
        operators,
        viewers,
        klyrod_service: service_state("klyrod.service"),
        needs_sudo: !readable,
    }
}

pub async fn run(action: AuthAction, json: bool) -> Result<bool> {
    match action {
        AuthAction::Status { data_dir } => {
            let report = build_status(&data_dir);
            if json {
                ui::print_json(&report)?;
                return Ok(true);
            }
            ui::header_line("Klyro Native Auth");
            ui::print_kv(&[
                ("Mode", report.mode.clone()),
                ("Users File", ui::dim(&report.users_file)),
                (
                    "Accounts",
                    if report.needs_sudo {
                        ui::dim("unreadable (re-run with sudo)")
                    } else {
                        format!(
                            "{} total ({} admin, {} operator, {} viewer)",
                            report.users_count, report.admins, report.operators, report.viewers
                        )
                    },
                ),
                ("klyrod.service", ui::state_badge(&report.klyrod_service)),
            ]);
            Ok(true)
        }
        AuthAction::List { data_dir } => {
            if !check_readable(&data_dir) {
                bail!(
                    "permission denied reading {} — re-run with sudo",
                    users_file_path(&data_dir).display()
                );
            }
            let users = NativeUserStore::open(&data_dir).list();
            if json {
                ui::print_json(&serde_json::json!({ "users": users }))?;
                return Ok(true);
            }
            if users.is_empty() {
                println!(
                    "{} No native users configured (running in bootstrap mode).",
                    ui::warn("!")
                );
                return Ok(true);
            }
            let mut tbl = ui::new_table(&["USERNAME", "DISPLAY NAME", "ROLE", "CREATED (MS)"]);
            for u in users {
                tbl.add_row(vec![
                    ui::bold(&u.username),
                    u.display_name,
                    u.role.as_str().to_string(),
                    u.created_at_ms.to_string(),
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        AuthAction::CreateUser {
            username,
            display_name,
            role,
            password,
            data_dir,
            no_restart,
        } => {
            let role = parse_role(&role)?;
            let pw = resolve_password("Password (min 8 chars)", password, json)?;
            let store = NativeUserStore::open(&data_dir);
            let created = store
                .create_user(&username, &display_name, role, &pw)
                .map_err(|e| ensure_writable_error(&data_dir, e))?;
            maybe_restart_klyrod(&data_dir, no_restart, json);
            if json {
                ui::print_json(&created)?;
            } else {
                println!(
                    "{} Created native user '{}' ({}).",
                    ui::ok("✓"),
                    created.username,
                    created.role.as_str()
                );
            }
            Ok(true)
        }
        AuthAction::ResetPassword {
            username,
            password,
            create,
            role,
            data_dir,
            no_restart,
        } => {
            let store = NativeUserStore::open(&data_dir);
            let exists = store
                .list()
                .iter()
                .any(|u| u.username.eq_ignore_ascii_case(username.trim()));
            if !exists && !create {
                bail!("user '{}' not found (pass --create to add it)", username.trim());
            }
            let pw = resolve_password("New password (min 8 chars)", password, json)?;
            if exists {
                store
                    .set_password(&username, &pw)
                    .map_err(|e| ensure_writable_error(&data_dir, e))?;
            } else {
                let role = parse_role(&role)?;
                store
                    .create_user(&username, "", role, &pw)
                    .map_err(|e| ensure_writable_error(&data_dir, e))?;
            }
            maybe_restart_klyrod(&data_dir, no_restart, json);
            if json {
                ui::print_json(&serde_json::json!({
                    "ok": true,
                    "username": username.trim().to_ascii_lowercase(),
                    "created": !exists,
                }))?;
            } else {
                let verb = if exists { "Updated password for" } else { "Created user" };
                println!("{} {verb} '{}'.", ui::ok("✓"), username.trim().to_ascii_lowercase());
            }
            Ok(true)
        }
        AuthAction::DeleteUser {
            username,
            data_dir,
            no_restart,
        } => {
            let store = NativeUserStore::open(&data_dir);
            let removed = store
                .delete_user(&username)
                .map_err(|e| ensure_writable_error(&data_dir, e))
                .context("delete user failed")?;
            if !removed {
                bail!("user '{}' not found", username.trim());
            }
            maybe_restart_klyrod(&data_dir, no_restart, json);
            if json {
                ui::print_json(&serde_json::json!({
                    "deleted": true,
                    "username": username.trim().to_ascii_lowercase(),
                }))?;
            } else {
                println!("{} Deleted user '{}'.", ui::ok("✓"), username.trim().to_ascii_lowercase());
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_data_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "klyroctl_native_auth_{label}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn native_auth_status_and_crud_roundtrip() {
        let dir = temp_data_dir("crud");
        assert_eq!(build_status(&dir).mode, "bootstrap (no users yet)");

        let store = NativeUserStore::open(&dir);
        store
            .create_user("admin", "Admin", Role::Admin, "correct-horse-1")
            .unwrap();
        store
            .create_user("viewer", "Viewer", Role::Viewer, "viewer-pass-1")
            .unwrap();

        let st = build_status(&dir);
        assert_eq!(st.mode, "native");
        assert_eq!(st.users_count, 2);
        assert_eq!(st.admins, 1);
        assert_eq!(st.viewers, 1);

        store.set_password("viewer", "new-viewer-pass-2").unwrap();
        assert!(store.verify_password("viewer", "new-viewer-pass-2").is_some());
        assert!(store.verify_password("viewer", "viewer-pass-1").is_none());

        assert!(store.delete_user("viewer").unwrap());
        assert!(store.delete_user("admin").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
