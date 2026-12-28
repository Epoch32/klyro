mod auth_cmd;
mod db_cmd;
mod hostname_cmd;
mod rbac_cmd;
mod reincarnate_cmd;
mod ui;
mod update_cmd;
mod vault_cmd;
mod workload_cmd;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use klyro_core::schema::{
    generate_core_schemas, load_plugin_schemas_dir, merge_plugin_config_schemas,
    write_schema_bundle,
};
use klyro_core::validate::ConfigBundle;
use klyro_proto::api::klyro_control_client::KlyroControlClient;
use klyro_proto::api::{
    ApplyRequest, DeleteSecretRequest, JoinClusterRequest, ListClusterNodesRequest,
    ListSecretsRequest, ManifestFile, PutSecretRequest, StatusRequest,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Identity};
use walkdir::WalkDir;

#[derive(Debug, Parser)]
#[command(
    name = "klyroctl",
    version,
    about = "Klyro CLI — manifest validator, schema sync, host ops, and cluster client",
    styles = ui::clap_styles()
)]
struct Cli {
    /// Control-plane gRPC endpoint (use http://... only when klyrod runs with --insecure).
    #[arg(long, global = true, default_value = "https://127.0.0.1:50051")]
    endpoint: String,

    /// Directory containing ca.crt, client.crt, and client.key for mTLS authentication.
    #[arg(long, global = true, default_value = ".klyro/data/pki")]
    pki_dir: PathBuf,

    /// Emit machine-readable JSON instead of styled tables.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate Klyro TOML manifests locally (syntax + cross-file semantics).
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
    /// Query cluster, Raft, vault, and resource status from klyrod.
    Status,
    /// Validate and atomically apply TOML manifests to klyrod via Raft.
    Apply {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage encrypted secrets stored in Klyro Vault.
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// Inspect Vault key protection, unseal Sealed Boot, or seal live Vault.
    Vault {
        #[command(subcommand)]
        action: vault_cmd::VaultAction,
    },
    /// Manage multi-node HA Raft cluster membership.
    Cluster {
        #[command(subcommand)]
        action: ClusterAction,
    },
    /// Convert a docker-compose.yml file into a Klyro TOML workload manifest.
    ImportCompose {
        file: PathBuf,
        #[arg(long, default_value = "sdn.default")]
        network: String,
    },
    /// Check, apply, or roll back live OS and Klyro appliance updates.
    Update {
        #[command(subcommand)]
        action: update_cmd::UpdateAction,
    },
    /// Manage live VM, LXC, and OCI container workloads.
    #[command(visible_aliases = ["wl", "vm", "lxc"])]
    Workload {
        #[command(subcommand)]
        action: workload_cmd::WorkloadAction,
    },
    /// Manage Klyro native user accounts and inspect auth status.
    Auth {
        #[command(subcommand)]
        action: auth_cmd::AuthAction,
    },
    /// Inspect and control managed PostgreSQL, Valkey, and MariaDB databases.
    #[command(visible_alias = "databases")]
    Db {
        #[command(subcommand)]
        action: db_cmd::DbAction,
    },
    /// Inspect RBAC roles, projects, bindings, delegations, and evaluate permission checks.
    #[command(visible_alias = "access")]
    Rbac {
        #[command(subcommand)]
        action: rbac_cmd::RbacAction,
    },
    /// View or atomically change the node hostname, Caddy domain, and SSO URLs.
    Hostname {
        #[command(subcommand)]
        action: hostname_cmd::HostnameAction,
    },
    /// Decrypt and restore a full bare-metal Klyro recovery bundle (.klyro.json).
    Restore {
        /// Path to the encrypted .klyro.json recovery bundle.
        bundle: PathBuf,
        /// Recovery passphrase (prompted interactively with masking if omitted).
        #[arg(long)]
        passphrase: Option<String>,
        /// Target Klyro data directory.
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
        /// Decrypt and inspect the bundle without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Skip restarting systemd services after restoring.
        #[arg(long)]
        no_restart: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SchemaAction {
    Export {
        #[arg(long, default_value = "schemas")]
        out_dir: PathBuf,
    },
    Sync {
        #[arg(long, default_value = ".klyro/schemas")]
        out_dir: PathBuf,
        #[arg(long, default_value = ".klyro/plugins")]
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

async fn connect(endpoint: &str, pki_dir: &Path) -> Result<KlyroControlClient<Channel>> {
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
        .with_context(|| format!("failed to connect to klyrod at {endpoint}"))?;
    Ok(KlyroControlClient::new(channel))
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
    let json = cli.json;
    match cli.command {
        Commands::Validate { paths, strict } => {
            let report = ConfigBundle::load_paths(&paths)
                .context("failed to load Klyro TOML manifests")?
                .validate();
            let (errs, warns) = (report.errors().count(), report.warnings().count());
            let passed = errs == 0 && (!strict || warns == 0);
            if json {
                ui::print_json(&serde_json::json!({
                    "ok": passed,
                    "files_checked": report.files_checked.len(),
                    "providers": report.providers_count,
                    "offloads": report.offloads_count,
                    "workloads": report.workloads_count,
                    "errors": errs,
                    "warnings": warns,
                    "diagnostics": report.diagnostics.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
                }))?;
                return Ok(passed);
            }
            for diag in &report.diagnostics {
                eprintln!("{diag}");
            }
            let icon = if passed { ui::ok("✓") } else { ui::err("✗") };
            println!(
                "{icon} Checked {} file(s): {} provider(s), {} offload(s), {} workload(s) — {} error(s), {} warning(s)",
                report.files_checked.len(),
                report.providers_count,
                report.offloads_count,
                report.workloads_count,
                errs,
                warns,
            );
            Ok(passed)
        }
        Commands::Schema {
            action: SchemaAction::Export { out_dir },
        } => {
            for path in write_schema_bundle(&generate_core_schemas()?, &out_dir)? {
                println!("{} Exported {}", ui::ok("✓"), path);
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
                println!("{} Synced {}", ui::ok("✓"), path);
            }
            println!(
                "{}",
                ui::dim(&format!(
                    "Merged {} plugin schema(s) from {}",
                    plugins.len(),
                    plugins_dir.display()
                ))
            );
            Ok(true)
        }
        Commands::Status => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            let st = client.get_status(StatusRequest {}).await?.into_inner();
            if json {
                ui::print_json(&serde_json::json!({
                    "node_id": st.node_id,
                    "raft_role": st.raft_role,
                    "raft_term": st.raft_term,
                    "last_applied_index": st.last_applied_index,
                    "vault_unsealed": st.vault_unsealed,
                    "providers": st.providers_count,
                    "offloads": st.offloads_count,
                    "workloads": st.workloads_count,
                    "secrets": st.secrets_count,
                }))?;
                return Ok(true);
            }
            ui::header_line(&format!("Klyro Node {}", st.node_id));
            ui::print_kv(&[
                ("Raft Role", ui::state_badge(&st.raft_role)),
                ("Raft Term / Index", format!("term {} · index #{}", st.raft_term, st.last_applied_index)),
                (
                    "Vault",
                    if st.vault_unsealed {
                        ui::state_badge("healthy") + "  (unsealed)"
                    } else {
                        ui::state_badge("failed") + "  (sealed)"
                    },
                ),
                (
                    "Resources",
                    format!(
                        "{} workloads · {} providers · {} offloads · {} secrets",
                        st.workloads_count, st.providers_count, st.offloads_count, st.secrets_count
                    ),
                ),
            ]);
            Ok(true)
        }
        Commands::Apply { paths, dry_run } => {
            let files = collect_manifest_files(&paths)?;
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            let resp = client
                .apply_manifests(ApplyRequest { files, dry_run })
                .await?
                .into_inner();
            let ok = resp.applied
                || (dry_run && resp.diagnostics.iter().all(|d| d.severity != "error"));
            if json {
                ui::print_json(&serde_json::json!({
                    "ok": ok,
                    "applied": resp.applied,
                    "raft_index": resp.raft_index,
                    "providers": resp.providers_count,
                    "offloads": resp.offloads_count,
                    "workloads": resp.workloads_count,
                    "diagnostics": resp.diagnostics.iter().map(|d| serde_json::json!({
                        "severity": d.severity, "file": d.file, "subject": d.subject, "message": d.message
                    })).collect::<Vec<_>>(),
                }))?;
                return Ok(ok);
            }
            for d in &resp.diagnostics {
                let sev = d.severity.to_uppercase();
                eprintln!("[{sev}] {} ({}): {}", d.file, d.subject, d.message);
            }
            if resp.applied {
                println!(
                    "{} Applied at Raft index {}: {} provider(s), {} offload(s), {} workload(s)",
                    ui::ok("✓"),
                    resp.raft_index,
                    resp.providers_count,
                    resp.offloads_count,
                    resp.workloads_count
                );
            } else if ok {
                println!(
                    "{} Dry-run OK: {} provider(s), {} offload(s), {} workload(s)",
                    ui::ok("✓"),
                    resp.providers_count,
                    resp.offloads_count,
                    resp.workloads_count
                );
            }
            Ok(ok)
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
                    if json {
                        ui::print_json(&serde_json::json!({
                            "vault_uri": resp.vault_uri, "raft_index": resp.raft_index
                        }))?;
                    } else {
                        println!(
                            "{} Stored {} {}",
                            ui::ok("✓"),
                            ui::bold(&resp.vault_uri),
                            ui::dim(&format!("(Raft index {})", resp.raft_index))
                        );
                    }
                }
                SecretAction::List => {
                    let resp = client.list_secrets(ListSecretsRequest {}).await?.into_inner();
                    if json {
                        ui::print_json(&resp.paths)?;
                    } else if resp.paths.is_empty() {
                        println!("{}", ui::dim("No secrets stored in Vault."));
                    } else {
                        let mut tbl = ui::new_table(&["VAULT URI"]);
                        for path in resp.paths {
                            tbl.add_row(vec![format!("vault://{path}")]);
                        }
                        println!("{tbl}");
                    }
                }
                SecretAction::Delete { path } => {
                    let resp = client
                        .delete_secret(DeleteSecretRequest { path: path.clone() })
                        .await?
                        .into_inner();
                    if json {
                        ui::print_json(&serde_json::json!({
                            "path": path, "deleted": resp.deleted, "raft_index": resp.raft_index
                        }))?;
                    } else if resp.deleted {
                        println!(
                            "{} Deleted vault://{path} {}",
                            ui::ok("✓"),
                            ui::dim(&format!("(Raft index {})", resp.raft_index))
                        );
                    } else {
                        println!("{} Secret vault://{path} not found", ui::warn("!"));
                    }
                }
            }
            Ok(true)
        }
        Commands::Vault { action } => {
            let client = connect(&cli.endpoint, &cli.pki_dir).await?;
            vault_cmd::run(client, action, json).await
        }
        Commands::Cluster { action } => {
            let mut client = connect(&cli.endpoint, &cli.pki_dir).await?;
            match action {
                ClusterAction::List => {
                    let resp = client
                        .list_cluster_nodes(ListClusterNodesRequest {})
                        .await?
                        .into_inner();
                    if json {
                        let nodes: Vec<_> = resp
                            .nodes
                            .iter()
                            .map(|n| {
                                serde_json::json!({
                                    "node_id": n.node_id,
                                    "addr": n.addr,
                                    "is_leader": n.is_leader,
                                    "is_voter": n.is_voter,
                                })
                            })
                            .collect();
                        ui::print_json(&serde_json::json!({
                            "leader_id": resp.leader_id, "nodes": nodes
                        }))?;
                        return Ok(true);
                    }
                    let mut tbl = ui::new_table(&["NODE", "ROLE", "GRPC ADDRESS"]);
                    for n in resp.nodes {
                        let role = if n.is_leader {
                            "leader"
                        } else if n.is_voter {
                            "voter"
                        } else {
                            "learner"
                        };
                        tbl.add_row(vec![
                            ui::bold(&format!("node-{}", n.node_id)),
                            ui::state_badge(role),
                            n.addr,
                        ]);
                    }
                    println!("{tbl}");
                }
                ClusterAction::Join { node_id, addr } => {
                    let resp = client
                        .join_cluster(JoinClusterRequest { node_id, addr: addr.clone() })
                        .await?
                        .into_inner();
                    println!(
                        "{} Joined node-{node_id} ({addr}) to cluster (leader: node-{})",
                        ui::ok("✓"),
                        resp.leader_id
                    );
                }
            }
            Ok(true)
        }
        Commands::ImportCompose { file, network } => {
            let yaml = std::fs::read_to_string(&file)
                .with_context(|| format!("failed to read {}", file.display()))?;
            let manifest = klyro_container::import_docker_compose_yaml(&yaml, &network)?;
            println!("#:schema ../schemas/workloads.schema.json\n");
            print!("{}", toml::to_string_pretty(&manifest)?);
            Ok(true)
        }
        Commands::Update { action } => {
            let client = connect(&cli.endpoint, &cli.pki_dir).await?;
            update_cmd::run(client, action, json).await
        }
        Commands::Workload { action } => {
            let client = connect(&cli.endpoint, &cli.pki_dir).await?;
            workload_cmd::run(client, action, json).await
        }
        Commands::Auth { action } => auth_cmd::run(action, json).await,
        Commands::Db { action } => db_cmd::run(action, json).await,
        Commands::Rbac { action } => rbac_cmd::run(action, json).await,
        Commands::Hostname { action } => hostname_cmd::run(action, json).await,
        Commands::Restore {
            bundle,
            passphrase,
            data_dir,
            dry_run,
            no_restart,
        } => {
            reincarnate_cmd::run_restore(&bundle, passphrase, &data_dir, dry_run, no_restart, json)
                .await
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("{} {err:#}", ui::err("error:"));
            ExitCode::FAILURE
        }
    }
}
