use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nexus_core::schema::{
    generate_core_schemas, load_plugin_schemas_dir, merge_plugin_config_schemas,
    write_schema_bundle,
};
use nexus_core::validate::ConfigBundle;
use nexus_proto::api::nexus_control_client::NexusControlClient;
use nexus_proto::api::{
    ApplyRequest, DeleteSecretRequest, JoinClusterRequest, ListClusterNodesRequest,
    ListSecretsRequest, ManifestFile, PutSecretRequest, StatusRequest,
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
