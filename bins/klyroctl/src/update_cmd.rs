use crate::ui;
use anyhow::Result;
use clap::Subcommand;
use klyro_proto::api::klyro_control_client::KlyroControlClient;
use klyro_proto::api::{
    ApplyUpdatesRequest, CheckUpdatesRequest, ListSnapshotsRequest, RollbackUpdateRequest,
    SetUpdateChannelRequest,
};
use tonic::transport::Channel;

#[derive(Debug, Subcommand)]
pub enum UpdateAction {
    /// Check for pending Klyro and Debian security updates.
    Check,
    /// Snapshot root (when ZFS/LVM-thin is present) and apply pending updates.
    Apply {
        #[arg(long)]
        klyro_only: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        skip_snapshot: bool,
        #[arg(long)]
        force: bool,
    },
    /// Switch release channel (stable, testing, nightly) or custom mirror URL.
    Channel {
        channel: String,
        #[arg(long)]
        repo_url: Option<String>,
    },
    /// List pre-upgrade root snapshots created by Klyro.
    Snapshots,
    /// Roll back root filesystem to a previous pre-upgrade snapshot.
    Rollback { snapshot_id: String },
}

pub async fn run(
    mut client: KlyroControlClient<Channel>,
    action: UpdateAction,
    json: bool,
) -> Result<bool> {
    match action {
        UpdateAction::Check => {
            let resp = client.check_updates(CheckUpdatesRequest {}).await?.into_inner();
            if json {
                ui::print_json(&serde_json::json!({
                    "channel": resp.channel,
                    "repo_url": resp.repo_url,
                    "snapshot_backend": resp.snapshot_backend,
                    "reboot_required": resp.reboot_required,
                    "pending_count": resp.pending.len(),
                }))?;
                return Ok(true);
            }
            ui::header_line("System Updates");
            ui::print_kv(&[
                (
                    "Channel",
                    format!("{} ({})", ui::bold(&resp.channel), ui::dim(&resp.repo_url)),
                ),
                ("Snapshots", resp.snapshot_backend),
                (
                    "Reboot Required",
                    if resp.reboot_required {
                        ui::warn("yes")
                    } else {
                        ui::ok("no")
                    },
                ),
            ]);
            if resp.pending.is_empty() {
                println!("\n{} System is up to date.", ui::ok("✓"));
            } else {
                println!();
                let mut tbl = ui::new_table(&["TYPE", "PACKAGE", "CURRENT", "CANDIDATE"]);
                for p in resp.pending {
                    let tag = if p.is_klyro_package {
                        ui::accent("klyro")
                    } else if p.requires_reboot {
                        ui::warn("reboot")
                    } else {
                        ui::dim("os")
                    };
                    tbl.add_row(vec![
                        tag,
                        ui::bold(&p.name),
                        p.current_version,
                        ui::ok(&p.candidate_version),
                    ]);
                }
                println!("{tbl}");
            }
        }
        UpdateAction::Apply {
            klyro_only,
            dry_run,
            skip_snapshot,
            force,
        } => {
            let resp = client
                .apply_updates(ApplyUpdatesRequest {
                    klyro_only,
                    dry_run,
                    skip_snapshot,
                    force,
                })
                .await?
                .into_inner();
            if json {
                ui::print_json(&serde_json::json!({
                    "snapshot_id": resp.snapshot_id,
                    "upgraded_packages": resp.upgraded_packages,
                    "reboot_required": resp.reboot_required,
                    "message": resp.message,
                }))?;
                return Ok(true);
            }
            if !resp.snapshot_id.is_empty() {
                println!("{} Pre-upgrade snapshot: {}", ui::dim("◆"), resp.snapshot_id);
            }
            if !resp.upgraded_packages.is_empty() {
                println!(
                    "{} Packages: {}",
                    ui::dim("◆"),
                    resp.upgraded_packages.join(", ")
                );
            }
            println!("{} {}", ui::ok("✓"), resp.message);
            if resp.reboot_required {
                println!(
                    "{} Reboot required to activate updated kernel/system packages.",
                    ui::warn("!")
                );
            }
        }
        UpdateAction::Channel { channel, repo_url } => {
            let resp = client
                .set_update_channel(SetUpdateChannelRequest {
                    channel,
                    repo_url: repo_url.unwrap_or_default(),
                })
                .await?
                .into_inner();
            if json {
                ui::print_json(&serde_json::json!({
                    "channel": resp.channel,
                    "repo_url": resp.repo_url,
                }))?;
            } else {
                println!(
                    "{} Update channel set to '{}' ({})",
                    ui::ok("✓"),
                    ui::bold(&resp.channel),
                    ui::dim(&resp.repo_url)
                );
            }
        }
        UpdateAction::Snapshots => {
            let resp = client
                .list_snapshots(ListSnapshotsRequest {})
                .await?
                .into_inner();
            if json {
                let items: Vec<_> = resp
                    .snapshots
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "id": s.id, "backend": s.backend, "created": s.created
                        })
                    })
                    .collect();
                ui::print_json(&items)?;
                return Ok(true);
            }
            if resp.snapshots.is_empty() {
                println!("{}", ui::dim("No pre-upgrade snapshots found."));
            } else {
                let mut tbl = ui::new_table(&["SNAPSHOT ID", "BACKEND", "CREATED"]);
                for s in resp.snapshots {
                    tbl.add_row(vec![ui::bold(&s.id), s.backend, ui::dim(&s.created)]);
                }
                println!("{tbl}");
            }
        }
        UpdateAction::Rollback { snapshot_id } => {
            let resp = client
                .rollback_update(RollbackUpdateRequest { snapshot_id })
                .await?
                .into_inner();
            if json {
                ui::print_json(&serde_json::json!({ "message": resp.message }))?;
            } else {
                println!("{} {}", ui::ok("✓"), resp.message);
            }
        }
    }
    Ok(true)
}
