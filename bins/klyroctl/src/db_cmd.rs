use crate::ui;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use comfy_table::{ContentArrangement, Table, presets::UTF8_HORIZONTAL_ONLY};
use klyro_db::presets::format_connection_uri;
use klyro_db::runtime::{probe_db_health, probe_db_state, tail_db_logs, unit_name};
use klyro_db::{DbInstanceRecord, DbStorageBackend, load_backups, load_registry, resolve_client_host};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Subcommand)]
pub enum DbAction {
    /// List all managed databases registered on this host.
    List {
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Show live health, storage, backup count, and redacted URI for a database.
    Status {
        id: String,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Tail recent database container logs.
    Logs {
        id: String,
        #[arg(long, default_value_t = 100)]
        lines: usize,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Start a managed database systemd unit.
    Start {
        id: String,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Stop a managed database systemd unit.
    Stop {
        id: String,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Restart a managed database systemd unit.
    Restart {
        id: String,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
}

fn find_record(data_dir: &Path, id: &str) -> Result<DbInstanceRecord> {
    load_registry(data_dir)
        .into_iter()
        .find(|r| r.id == id)
        .with_context(|| format!("managed database '{id}' not found in {}", data_dir.display()))
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

async fn run_systemctl_action(verb: &str, id: &str) -> Result<()> {
    let unit = unit_name(id);
    let out = Command::new("systemctl")
        .args([verb, &unit])
        .output()
        .await
        .with_context(|| format!("failed to run systemctl {verb} {unit}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "{}",
            if stderr.is_empty() {
                format!("systemctl {verb} {unit} exited with {}", out.status)
            } else {
                stderr
            }
        );
    }
    Ok(())
}

pub async fn run(action: DbAction, json: bool) -> Result<bool> {
    match action {
        DbAction::List { data_dir } => {
            let reg = load_registry(&data_dir);
            if json {
                let mut rows = Vec::with_capacity(reg.len());
                for rec in reg {
                    let state = probe_db_state(&rec.id);
                    let host = resolve_client_host(&rec.host_bind);
                    let redacted = format_connection_uri(&rec, &host, "••••••••");
                    rows.push(serde_json::json!({
                        "id": rec.id,
                        "name": rec.name,
                        "engine": rec.engine,
                        "version": rec.version,
                        "state": state,
                        "endpoint": format!("{}:{}", rec.host_bind, rec.port),
                        "tls_enabled": rec.tls_enabled,
                        "storage_backend": rec.storage_backend,
                        "parent_id": rec.parent_id,
                        "expires_at_ms": rec.expires_at_ms,
                        "uri_redacted": redacted,
                    }));
                }
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(true);
            }
            if reg.is_empty() {
                println!("{}", ui::dim("No managed databases registered."));
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["ID", "Engine", "Version", "State", "Endpoint", "Storage", "Branch"]);
            for rec in reg {
                let state = probe_db_state(&rec.id);
                let storage = match rec.storage_backend {
                    DbStorageBackend::ZfsDataset => "zfs",
                    DbStorageBackend::Directory => "dir",
                };
                let branch = rec
                    .parent_id
                    .as_deref()
                    .map(|p| format!("← {p}"))
                    .unwrap_or_else(|| "—".into());
                tbl.add_row([
                    rec.id,
                    rec.engine.display_name().to_string(),
                    rec.version,
                    ui::state_badge(&state),
                    format!("{}:{}", rec.host_bind, rec.port),
                    storage.to_string(),
                    branch,
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        DbAction::Status { id, data_dir } => {
            let rec = find_record(&data_dir, &id)?;
            let state = probe_db_state(&rec.id);
            let health = probe_db_health(&rec, &data_dir).await;
            let backups = load_backups(&data_dir, &rec.id);
            let host = resolve_client_host(&rec.host_bind);
            let redacted = format_connection_uri(&rec, &host, "••••••••");
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "database": rec,
                        "state": state,
                        "health": health,
                        "backups_count": backups.len(),
                        "uri_redacted": redacted,
                    }))?
                );
                return Ok(true);
            }
            println!("{} ({})", ui::bold(&rec.name), rec.id);
            println!("  Engine:   {} {}", rec.engine.display_name(), rec.version);
            println!("  State:    {}", ui::state_badge(&state));
            println!(
                "  Endpoint: {}:{} (TLS: {})",
                rec.host_bind,
                rec.port,
                if rec.tls_enabled { "on" } else { "off" }
            );
            println!(
                "  Health:   {} (disk: {})",
                if health.reachable {
                    format!("reachable ({} ms)", health.latency_ms)
                } else {
                    "unreachable".into()
                },
                format_bytes(health.data_size_bytes)
            );
            println!("  Backups:  {}", backups.len());
            println!("  URI:      {redacted}");
            Ok(true)
        }
        DbAction::Logs { id, lines, data_dir } => {
            let _ = find_record(&data_dir, &id)?;
            let logs = tail_db_logs(&data_dir, &id, lines);
            if logs.is_empty() {
                println!("{}", ui::dim("(no logs yet)"));
            } else {
                println!("{logs}");
            }
            Ok(true)
        }
        DbAction::Start { id, data_dir } => {
            let _ = find_record(&data_dir, &id)?;
            run_systemctl_action("start", &id).await?;
            println!("{} Started database '{id}'", ui::ok("✓"));
            Ok(true)
        }
        DbAction::Stop { id, data_dir } => {
            let _ = find_record(&data_dir, &id)?;
            run_systemctl_action("stop", &id).await?;
            println!("{} Stopped database '{id}'", ui::ok("✓"));
            Ok(true)
        }
        DbAction::Restart { id, data_dir } => {
            let _ = find_record(&data_dir, &id)?;
            run_systemctl_action("restart", &id).await?;
            println!("{} Restarted database '{id}'", ui::ok("✓"));
            Ok(true)
        }
    }
}
