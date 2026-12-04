use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexus_core::schema::{
    generate_core_schemas, load_plugin_schemas_dir, merge_plugin_config_schemas,
    write_schema_bundle,
};
use nexus_core::validate::ConfigBundle;
use nexus_proto::api::nexus_control_client::NexusControlClient;
use nexus_proto::api::{
    ApplyRequest, ApplyUpdatesRequest, CheckUpdatesRequest, DeleteSecretRequest,
    GetWorkloadLogsRequest, InspectWorkloadRequest, JoinClusterRequest, ListClusterNodesRequest,
    ListSecretsRequest, ListSnapshotsRequest, ListWorkloadsRequest, ManifestFile,
    PutSecretRequest, RestartWorkloadRequest, RollbackUpdateRequest, SetUpdateChannelRequest,
    StartWorkloadRequest, StatusRequest, StopWorkloadRequest,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Identity};
use walkdir::WalkDir;

#[derive(Debug, Parser)]
#[command(name = "nexusctl", version, about = "Nexus CLI — manifest validator, schema sync, and cluster client")]
struct Cli {
    /// Control-plane gRPC endpoint (use http://... only when nexusd runs with --insecure).
    #[arg(long, global = true, default_value = "https://127.0.0.1:50051")]
    endpoint: String,

    /// Directory containing ca.crt, client.crt, and client.key for mTLS authentication.
    #[arg(long, global = true, default_value = ".nexus/data/pki")]
    pki_dir: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate Nexus TOML manifests locally (syntax + cross-file semantics).
    Validate {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long)]
        strict: bool,
    },
    /// Export or sync JSON Schemas for VS Code / Taplo.
    Schema {
        #[command(subcommand)]
        action: SchemaAction,
    },
    /// Query cluster, Raft, vault, and resource status from nexusd.
    Status,
    /// Validate and atomically apply TOML manifests to nexusd via Raft.
    Apply {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage encrypted secrets stored in Nexus Vault.
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// Manage multi-node HA Raft cluster membership.
    Cluster {
        #[command(subcommand)]
        action: ClusterAction,
    },
    /// Convert a docker-compose.yml file into a Nexus TOML workload manifest.
    ImportCompose {
        file: PathBuf,
        #[arg(long, default_value = "sdn.default")]
        network: String,
    },
    /// Check, apply, or roll back live OS and Nexus appliance updates.
    Update {
        #[command(subcommand)]
        action: UpdateAction,
    },
    /// Manage live VM, LXC, and OCI container workloads.
    #[command(visible_aliases = ["wl", "vm", "lxc"])]
    Workload {
        #[command(subcommand)]
        action: WorkloadAction,
    },
}

#[derive(Debug, Subcommand)]
enum SchemaAction {
    Export {
        #[arg(long, default_value = "schemas")]
        out_dir: PathBuf,
    },
    Sync {
        #[arg(long, default_value = ".nexus/schemas")]
        out_dir: PathBuf,
        #[arg(long, default_value = ".nexus/plugins")]
        plugins_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum SecretAction {
    Set { path: String, value: String },
    List,
    Delete { path: String },
}

#[derive(Debug, Subcommand)]
enum ClusterAction {
    /// List Raft cluster nodes, voters, and current leader.
    List,
    /// Add a peer node (`--join`) to this leader's Raft quorum.
    Join { node_id: u64, addr: String },
}

#[derive(Debug, Subcommand)]
enum UpdateAction {
    /// Check for pending Nexus and Debian security updates.
    Check,
    /// Snapshot root (when ZFS/LVM-thin is present) and apply pending updates.
    Apply {
        /// Upgrade only Nexus packages (never requires a host reboot).
        #[arg(long)]
        nexus_only: bool,
        /// Show what would be upgraded without modifying the system.
        #[arg(long)]
        dry_run: bool,
        /// Skip taking a pre-upgrade ZFS/LVM snapshot.
        #[arg(long)]
        skip_snapshot: bool,
        /// Override Raft quorum safety check on rebooting updates.
        #[arg(long)]
        force: bool,
    },
    /// Switch release channel (stable, testing, nightly) or custom mirror URL.
    Channel {
        channel: String,
        #[arg(long)]
        repo_url: Option<String>,
    },
    /// List pre-upgrade root snapshots created by Nexus.
    Snapshots,
    /// Roll back root filesystem to a previous pre-upgrade snapshot.
    Rollback { snapshot_id: String },
}

#[derive(Debug, Subcommand)]
enum WorkloadAction {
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

async fn connect(endpoint: &str, pki_dir: &Path) -> Result<NexusControlClient<Channel>> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut ep = Channel::from_shared(endpoint.to_string())?;
    if endpoint.starts_with("https://") {
        let ca = std::fs::read_to_string(pki_dir.join("ca.crt"))
            .with_context(|| format!("missing CA cert in {}", pki_dir.display()))?;
        let cert = std::fs::read_to_string(pki_dir.join("client.crt"))?;
        let key = std::fs::read_to_string(pki_dir.join("client.key"))?;
        let tls = ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(ca))
            .identity(Identity::from_pem(cert, key));
        ep = ep.tls_config(tls)?;
    }
    let channel = ep
        .connect()
        .await
        .with_context(|| format!("failed to connect to nexusd at {endpoint}"))?;
    Ok(NexusControlClient::new(channel))
}

fn collect_manifest_files(paths: &[PathBuf]) -> Result<Vec<ManifestFile>> {
    let mut files = Vec::new();
    for p in paths {
        if p.is_dir() {
            for entry in WalkDir::new(p).into_iter().filter_map(Result::ok) {
                let path = entry.path();
                let name = path.file_name().and_then(|n| n.to_str());
                if path.is_file()
                    && path.extension().and_then(|e| e.to_str()) == Some("toml")
                    && !matches!(name, Some("Cargo.toml" | "taplo.toml"))
                {
                    files.push(path.to_path_buf());
                }
            }
        } else {
            files.push(p.clone());
        }
    }
    files.sort();
    files.dedup();
    files
        .into_iter()
        .map(|path| {
            let toml_content = std::fs::read_to_string(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            Ok(ManifestFile {
                path: path.display().to_string(),
                toml_content,
            })
        })
        .collect()
}

async fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Commands::Validate { paths, strict } => {
            let report = ConfigBundle::load_paths(&paths)
                .context("failed to load Nexus TOML manifests")?
                .validate();
            for diag in &report.diagnostics {
                eprintln!("{diag}");
            }
            let (errs, warns) = (report.errors().count(), report.warnings().count());
            println!(
                "Checked {} file(s): {} provider(s), {} offload(s), {} workload(s) — {errs} error(s), {warns} warning(s)",
                report.files_checked.len(),
                report.providers_count,
                report.offloads_count,
                report.workloads_count,
            );
            Ok(errs == 0 && (!strict || warns == 0))
        }
        Commands::Schema {
            action: SchemaAction::Export { out_dir },
        } => {
            for path in write_schema_bundle(&generate_core_schemas()?, &out_dir)? {
                println!("Exported {path}");
            }
            Ok(true)
        }
        Commands::Schema {
            action: SchemaAction::Sync { out_dir, plugins_dir },
        } => {
            let mut bundle = generate_core_schemas()?;
            let plugins = load_plugin_schemas_dir(&plugins_dir)?;
            merge_plugin_config_schemas(&mut bundle.providers, &plugins);
            for path in write_schema_bundle(&bundle, &out_dir)? {
                println!("Synced {path}");
            }
            println!("Merged {} plugin schema(s) from {}", plugins.len(), plugins_dir.display());
            Ok(true)
        }
        Commands::Status => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            let st = client.get_status(StatusRequest {}).await?.into_inner();
            println!(
                "Node {} ({}) | term={} applied={} | vault={} | providers={} offloads={} workloads={} secrets={}",
                st.node_id,
                st.raft_role,
                st.raft_term,
                st.last_applied_index,
                if st.vault_unsealed { "unsealed" } else { "sealed" },
                st.providers_count,
                st.offloads_count,
                st.workloads_count,
                st.secrets_count,
            );
            Ok(true)
        }
        Commands::Apply { paths, dry_run } => {
            let files = collect_manifest_files(&paths)?;
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            let resp = client
                .apply_manifests(ApplyRequest { files, dry_run })
                .await?
                .into_inner();
            for d in &resp.diagnostics {
                eprintln!("[{}] {} ({}): {}", d.severity.to_uppercase(), d.file, d.subject, d.message);
            }
            if resp.applied {
                println!(
                    "Applied at Raft index {}: {} provider(s), {} offload(s), {} workload(s)",
                    resp.raft_index, resp.providers_count, resp.offloads_count, resp.workloads_count
                );
                Ok(true)
            } else if dry_run && resp.diagnostics.iter().all(|d| d.severity != "error") {
                println!(
                    "Dry-run OK: {} provider(s), {} offload(s), {} workload(s)",
                    resp.providers_count, resp.offloads_count, resp.workloads_count
                );
                Ok(true)
            } else {
                Ok(false)
            }
        }
        Commands::Secret { action } => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            match action {
                SecretAction::Set { path, value } => {
                    let resp = client
                        .put_secret(PutSecretRequest {
                            path,
                            plaintext: value.into_bytes(),
                        })
                        .await?
                        .into_inner();
                    println!("Stored {} (Raft index {})", resp.vault_uri, resp.raft_index);
                }
                SecretAction::List => {
                    let resp = client.list_secrets(ListSecretsRequest {}).await?.into_inner();
                    for path in resp.paths {
                        println!("vault://{path}");
                    }
                }
                SecretAction::Delete { path } => {
                    let resp = client
                        .delete_secret(DeleteSecretRequest { path: path.clone() })
                        .await?
                        .into_inner();
                    if resp.deleted {
                        println!("Deleted vault://{path} (Raft index {})", resp.raft_index);
                    } else {
                        println!("Secret vault://{path} not found");
                    }
                }
            }
            Ok(true)
        }
        Commands::Cluster { action } => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            match action {
                ClusterAction::List => {
                    let resp = client
                        .list_cluster_nodes(ListClusterNodesRequest {})
                        .await?
                        .into_inner();
                    println!("Leader: node {}", resp.leader_id);
                    for n in resp.nodes {
                        let role = if n.is_leader {
                            "leader"
                        } else if n.is_voter {
                            "voter"
                        } else {
                            "learner"
                        };
                        println!("  node {} ({}) — {role}", n.node_id, n.addr);
                    }
                }
                ClusterAction::Join { node_id, addr } => {
                    let resp = client
                        .join_cluster(JoinClusterRequest { node_id, addr: addr.clone() })
                        .await?
                        .into_inner();
                    println!(
                        "Joined node {node_id} ({addr}) to cluster (leader: node {})",
                        resp.leader_id
                    );
                }
            }
            Ok(true)
        }
        Commands::ImportCompose { file, network } => {
            let yaml = std::fs::read_to_string(&file)
                .with_context(|| format!("failed to read {}", file.display()))?;
            let manifest = nexus_container::import_docker_compose_yaml(&yaml, &network)?;
            println!("#:schema ../schemas/workloads.schema.json\n");
            print!("{}", toml::to_string_pretty(&manifest)?);
            Ok(true)
        }
        Commands::Update { action } => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            match action {
                UpdateAction::Check => {
                    let resp = client
                        .check_updates(CheckUpdatesRequest {})
                        .await?
                        .into_inner();
                    println!(
                        "Channel: {} ({})\nSnapshot backend: {}\nReboot required: {}",
                        resp.channel, resp.repo_url, resp.snapshot_backend, resp.reboot_required
                    );
                    if resp.pending.is_empty() {
                        println!("System is up to date.");
                    } else {
                        println!("Pending updates ({}):", resp.pending.len());
                        for p in resp.pending {
                            let tag = if p.is_nexus_package {
                                "[nexus]"
                            } else if p.requires_reboot {
                                "[reboot]"
                            } else {
                                "[os]"
                            };
                            println!(
                                "  {tag:<8} {} {} -> {}",
                                p.name, p.current_version, p.candidate_version
                            );
                        }
                    }
                }
                UpdateAction::Apply {
                    nexus_only,
                    dry_run,
                    skip_snapshot,
                    force,
                } => {
                    let resp = client
                        .apply_updates(ApplyUpdatesRequest {
                            nexus_only,
                            dry_run,
                            skip_snapshot,
                            force,
                        })
                        .await?
                        .into_inner();
                    if !resp.snapshot_id.is_empty() {
                        println!("Pre-upgrade snapshot: {}", resp.snapshot_id);
                    }
                    if !resp.upgraded_packages.is_empty() {
                        println!("Packages: {}", resp.upgraded_packages.join(", "));
                    }
                    println!("{}", resp.message);
                    if resp.reboot_required {
                        println!("Note: reboot required to activate updated kernel/system packages.");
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
                    println!("Update channel set to '{}' ({})", resp.channel, resp.repo_url);
                }
                UpdateAction::Snapshots => {
                    let resp = client
                        .list_snapshots(ListSnapshotsRequest {})
                        .await?
                        .into_inner();
                    if resp.snapshots.is_empty() {
                        println!("No pre-upgrade snapshots found.");
                    } else {
                        for s in resp.snapshots {
                            println!("  {} ({}) — {}", s.id, s.backend, s.created);
                        }
                    }
                }
                UpdateAction::Rollback { snapshot_id } => {
                    let resp = client
                        .rollback_update(RollbackUpdateRequest { snapshot_id })
                        .await?
                        .into_inner();
                    println!("{}", resp.message);
                }
            }
            Ok(true)
        }
        Commands::Workload { action } => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            match action {
                WorkloadAction::List { kind } => {
                    let resp = client
                        .list_workloads(ListWorkloadsRequest {
                            kind_filter: kind.unwrap_or_default(),
                        })
                        .await?
                        .into_inner();
                    if resp.workloads.is_empty() {
                        println!("No workloads declared. Apply a workloads TOML manifest first.");
                    } else {
                        println!(
                            "{:<20} {:<22} {:<10} {:<16} {:<6} MEMORY",
                            "ID", "KIND", "STATE", "IP", "VCPU"
                        );
                        for w in resp.workloads {
                            let mem_mib = w.memory_bytes / (1024 * 1024);
                            println!(
                                "{:<20} {:<22} {:<10} {:<16} {:<6} {} MiB",
                                w.id, w.kind, w.state, w.ip, w.vcpus, mem_mib
                            );
                        }
                    }
                }
                WorkloadAction::Start { id, dry_run } => {
                    let resp = client
                        .start_workload(StartWorkloadRequest { id, dry_run })
                        .await?
                        .into_inner();
                    if let Some(w) = resp.workload {
                        println!("{} [{}] ip={} {}", w.id, w.state, w.ip, w.message);
                    }
                }
                WorkloadAction::Stop { id, force } => {
                    let resp = client
                        .stop_workload(StopWorkloadRequest { id, force })
                        .await?
                        .into_inner();
                    if let Some(w) = resp.workload {
                        println!("{} [{}] {}", w.id, w.state, w.message);
                    }
                }
                WorkloadAction::Restart { id } => {
                    let resp = client
                        .restart_workload(RestartWorkloadRequest { id })
                        .await?
                        .into_inner();
                    if let Some(w) = resp.workload {
                        println!("{} [{}] ip={} {}", w.id, w.state, w.ip, w.message);
                    }
                }
                WorkloadAction::Inspect { id } => {
                    let resp = client
                        .inspect_workload(InspectWorkloadRequest { id })
                        .await?
                        .into_inner();
                    if let Some(w) = resp.workload {
                        println!("ID:       {}", w.id);
                        println!("Kind:     {}", w.kind);
                        println!("State:    {} (pid: {})", w.state, w.pid);
                        println!("IP:       {}", w.ip);
                        if !w.dns_name.is_empty() {
                            println!("DNS:      {}", w.dns_name);
                        }
                        println!(
                            "Compute:  {} vCPU / {} MiB",
                            w.vcpus,
                            w.memory_bytes / (1024 * 1024)
                        );
                        println!("Log:      {}", w.log_path);
                        println!("Command:  {}", w.command_line);
                        if !resp.config_preview.is_empty() {
                            println!("\n--- Generated Config ---\n{}", resp.config_preview);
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
                    if resp.logs.is_empty() {
                        println!("(no logs yet)");
                    } else {
                        println!("{}", resp.logs);
                    }
                }
            }
            Ok(true)
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}
