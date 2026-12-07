use crate::ui;
use anyhow::Result;
use clap::Subcommand;
use klyro_proto::api::klyro_control_client::KlyroControlClient;
use klyro_proto::api::{
    GetWorkloadLogsRequest, InspectWorkloadRequest, ListWorkloadsRequest, RestartWorkloadRequest,
    StartWorkloadRequest, StopWorkloadRequest,
};
use tonic::transport::Channel;

#[derive(Debug, Subcommand)]
pub enum WorkloadAction {
    /// List declared VMs, LXCs, and OCI containers with live state and IPs.
    List {
        /// Optional kind filter: vm, lxc, or oci.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Start a VM, LXC, or OCI container workload.
    Start {
        id: String,
        /// Show the rendered launch command and assigned IP without spawning.
        #[arg(long)]
        dry_run: bool,
    },
    /// Stop a running workload.
    Stop {
        id: String,
        /// Force-kill (SIGKILL / lxc-stop -k).
        #[arg(long)]
        force: bool,
    },
    /// Restart a workload cleanly.
    Restart { id: String },
    /// Show detailed status, launch command, and generated config (e.g. LXC config).
    Inspect { id: String },
    /// Print recent console/runtime logs for a workload.
    Logs {
        id: String,
        #[arg(long, default_value_t = 100)]
        tail: u32,
    },
}

pub async fn run(
    mut client: KlyroControlClient<Channel>,
    action: WorkloadAction,
    json: bool,
) -> Result<bool> {
    match action {
        WorkloadAction::List { kind } => {
            let resp = client
                .list_workloads(ListWorkloadsRequest {
                    kind_filter: kind.unwrap_or_default(),
                })
                .await?
                .into_inner();
            if json {
                let items: Vec<_> = resp
                    .workloads
                    .iter()
                    .map(|w| {
                        serde_json::json!({
                            "id": w.id,
                            "kind": w.kind,
                            "state": w.state,
                            "ip": w.ip,
                            "dns_name": w.dns_name,
                            "vcpus": w.vcpus,
                            "memory_bytes": w.memory_bytes,
                            "pid": w.pid,
                        })
                    })
                    .collect();
                ui::print_json(&items)?;
                return Ok(true);
            }
            if resp.workloads.is_empty() {
                println!("{}", ui::dim("No workloads declared. Apply a workloads TOML manifest first."));
                return Ok(true);
            }
            let mut tbl = ui::new_table(&["ID", "KIND", "STATE", "IP", "VCPU", "MEMORY"]);
            for w in resp.workloads {
                let mem_mib = w.memory_bytes / (1024 * 1024);
                tbl.add_row(vec![
                    ui::bold(&w.id),
                    ui::dim(&w.kind),
                    ui::state_badge(&w.state),
                    w.ip,
                    w.vcpus.to_string(),
                    format!("{mem_mib} MiB"),
                ]);
            }
            println!("{tbl}");
        }
        WorkloadAction::Start { id, dry_run } => {
            let resp = client
                .start_workload(StartWorkloadRequest { id, dry_run })
                .await?
                .into_inner();
            if let Some(w) = resp.workload {
                if json {
                    ui::print_json(&serde_json::json!({
                        "id": w.id, "state": w.state, "ip": w.ip, "message": w.message
                    }))?;
                } else {
                    println!(
                        "{} {}  ip={}  {}",
                        ui::bold(&w.id),
                        ui::state_badge(&w.state),
                        w.ip,
                        ui::dim(&w.message)
                    );
                }
            }
        }
        WorkloadAction::Stop { id, force } => {
            let resp = client
                .stop_workload(StopWorkloadRequest { id, force })
                .await?
                .into_inner();
            if let Some(w) = resp.workload {
                if json {
                    ui::print_json(&serde_json::json!({
                        "id": w.id, "state": w.state, "message": w.message
                    }))?;
                } else {
                    println!(
                        "{} {}  {}",
                        ui::bold(&w.id),
                        ui::state_badge(&w.state),
                        ui::dim(&w.message)
                    );
                }
            }
        }
        WorkloadAction::Restart { id } => {
            let resp = client
                .restart_workload(RestartWorkloadRequest { id })
                .await?
                .into_inner();
            if let Some(w) = resp.workload {
                if json {
                    ui::print_json(&serde_json::json!({
                        "id": w.id, "state": w.state, "ip": w.ip, "message": w.message
                    }))?;
                } else {
                    println!(
                        "{} {}  ip={}  {}",
                        ui::bold(&w.id),
                        ui::state_badge(&w.state),
                        w.ip,
                        ui::dim(&w.message)
                    );
                }
            }
        }
        WorkloadAction::Inspect { id } => {
            let resp = client
                .inspect_workload(InspectWorkloadRequest { id })
                .await?
                .into_inner();
            if let Some(w) = resp.workload {
                if json {
                    ui::print_json(&serde_json::json!({
                        "id": w.id,
                        "kind": w.kind,
                        "state": w.state,
                        "pid": w.pid,
                        "ip": w.ip,
                        "dns_name": w.dns_name,
                        "vcpus": w.vcpus,
                        "memory_bytes": w.memory_bytes,
                        "log_path": w.log_path,
                        "command_line": w.command_line,
                        "config_preview": resp.config_preview,
                    }))?;
                    return Ok(true);
                }
                ui::header_line(&format!("Workload {}", w.id));
                let mut rows = vec![
                    ("Kind", w.kind),
                    ("State", format!("{} (pid: {})", ui::state_badge(&w.state), w.pid)),
                    ("IP", w.ip),
                ];
                if !w.dns_name.is_empty() {
                    rows.push(("DNS", w.dns_name));
                }
                rows.push((
                    "Compute",
                    format!("{} vCPU / {} MiB", w.vcpus, w.memory_bytes / (1024 * 1024)),
                ));
                rows.push(("Log", w.log_path));
                rows.push(("Command", ui::dim(&w.command_line)));
                ui::print_kv(&rows);
                if !resp.config_preview.is_empty() {
                    println!("\n{}\n{}", ui::dim("--- Generated Config ---"), resp.config_preview);
                }
            }
        }
        WorkloadAction::Logs { id, tail } => {
            let resp = client
                .get_workload_logs(GetWorkloadLogsRequest {
                    id,
                    tail_lines: tail,
                })
                .await?
                .into_inner();
            if json {
                ui::print_json(&serde_json::json!({ "logs": resp.logs }))?;
            } else if resp.logs.is_empty() {
                println!("{}", ui::dim("(no logs yet)"));
            } else {
                println!("{}", resp.logs);
            }
        }
    }
    Ok(true)
}
