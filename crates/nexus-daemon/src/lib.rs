pub mod service;
pub mod workloads;

use anyhow::Result;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use nexus_engine_media::{MediaOriginState, TranscodeDispatcher, build_media_router};
use nexus_engine_s3::{DiskLruCache, S3GatewayState, build_s3_router};
use nexus_offload_router::{HealthTracker, OffloadRouter};
use nexus_proto::api::nexus_control_server::NexusControlServer;
use nexus_raft::NexusRaft;
use nexus_sdn::SplitDnsZone;
use nexus_telemetry::{SpendLedger, TelemetryHandle};
use nexus_updater::{DEFAULT_SOURCES_PATH, SnapshotBackend, UpdateManager};
use nexus_vault::{ClusterCa, MasterKey, Vault};
use nexus_wasm_host::{PluginLimits, WasmPluginHost};
use serde::Serialize;
use service::ControlService;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tonic::transport::{Certificate, ClientTlsConfig, Identity, Server, ServerTlsConfig};
use workloads::WorkloadSupervisor;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub node_id: u64,
    pub data_dir: PathBuf,
    pub grpc_listen: SocketAddr,
    pub http_listen: Option<SocketAddr>,
    pub insecure: bool,
    pub bootstrap_self: bool,
}

pub struct PkiFiles {
    pub ca_cert_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
    pub client_cert_pem: String,
    pub client_key_pem: String,
}

/// Ensures Cluster Root CA, server mTLS cert, and default `nexusctl` client cert exist on disk.
pub fn ensure_pki(pki_dir: &Path, node_id: u64) -> Result<PkiFiles> {
    let ca = ClusterCa::load_or_create(pki_dir, "nexus")?;
    let srv_cert = pki_dir.join("server.crt");
    let srv_key = pki_dir.join("server.key");
    if !srv_cert.exists() || !srv_key.exists() {
        ca.issue_server_cert(
            &format!("nexusd-node-{node_id}"),
            vec!["localhost".into(), "127.0.0.1".into()],
        )?
        .write_to(&srv_cert, &srv_key)?;
    }

    let cli_cert = pki_dir.join("client.crt");
    let cli_key = pki_dir.join("client.key");
    if !cli_cert.exists() || !cli_key.exists() {
        ca.issue_client_cert("nexusctl-admin")?
            .write_to(&cli_cert, &cli_key)?;
    }

    Ok(PkiFiles {
        ca_cert_pem: ca.cert_pem(),
        server_cert_pem: std::fs::read_to_string(&srv_cert)?,
        server_key_pem: std::fs::read_to_string(&srv_key)?,
        client_cert_pem: std::fs::read_to_string(&cli_cert)?,
        client_key_pem: std::fs::read_to_string(&cli_key)?,
    })
}

#[derive(Serialize)]
struct HttpStatus {
    node_id: u64,
    raft_role: String,
    raft_term: u64,
    last_applied_index: u64,
    providers: usize,
    offloads: usize,
    workloads: usize,
    secrets: usize,
}

async fn http_health() -> &'static str {
    "ok\n"
}

async fn http_status(State(svc): State<ControlService>) -> Json<HttpStatus> {
    let rs = svc.raft.status();
    let st = svc.raft.state();
    Json(HttpStatus {
        node_id: rs.node_id,
        raft_role: rs.role,
        raft_term: rs.current_term,
        last_applied_index: rs.last_applied_index,
        providers: st.providers.len(),
        offloads: st.offloads.len(),
        workloads: st.workloads.len(),
        secrets: st.secrets.len(),
    })
}

pub fn build_http_router(svc: ControlService) -> Router {
    Router::new()
        .route("/healthz", get(http_health))
        .route("/v1/status", get(http_status))
        .with_state(svc)
}

pub async fn init_control_service(cfg: &DaemonConfig) -> Result<(ControlService, Option<PkiFiles>)> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    std::fs::create_dir_all(&cfg.data_dir)?;
    let master_key = MasterKey::load_or_create(&cfg.data_dir.join("master.key"))?;
    let vault = Arc::new(Vault::new(master_key));

    let pki = if cfg.insecure {
        None
    } else {
        Some(ensure_pki(&cfg.data_dir.join("pki"), cfg.node_id)?)
    };

    let raft_client_tls = pki.as_ref().map(|p| {
        ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(&p.ca_cert_pem))
            .identity(Identity::from_pem(&p.client_cert_pem, &p.client_key_pem))
    });

    let raft = NexusRaft::open_with_options(
        cfg.node_id,
        cfg.grpc_listen.to_string(),
        &cfg.data_dir.join("state.redb"),
        cfg.bootstrap_self,
        raft_client_tls,
    )
    .await?;

    let telemetry = TelemetryHandle::spawn(std::time::Duration::from_secs(1), "/");
    let wasm_host = Arc::new(WasmPluginHost::new(PluginLimits::default())?);
    let router = OffloadRouter::new(telemetry, SpendLedger::new(), HealthTracker::default())
        .with_plugin_host(wasm_host);
    let cache = DiskLruCache::new(cfg.data_dir.join("s3-cache"), 256 * 1024 * 1024)?;
    let s3_state = S3GatewayState::new(
        router.clone(),
        vault.clone(),
        cache,
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let dns_zone = SplitDnsZone::new(Ipv4Addr::LOCALHOST);
    let sources_path = std::env::var_os("NEXUS_APT_SOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOURCES_PATH));
    let updater = UpdateManager::new(sources_path, SnapshotBackend::detect_host());
    let workloads = WorkloadSupervisor::new(&cfg.data_dir);

    let svc = ControlService {
        raft,
        vault,
        router,
        s3_state,
        dns_zone,
        updater,
        workloads,
    };
    svc.sync_live_engines(&svc.raft.state())
        .map_err(anyhow::Error::msg)?;

    Ok((svc, pki))
}

pub fn build_live_s3_router(svc: &ControlService) -> Router {
    build_s3_router(svc.s3_state.clone())
}

pub fn build_live_media_router(svc: &ControlService) -> Router {
    let dispatcher = Arc::new(TranscodeDispatcher::new(
        svc.router.clone(),
        None,
        "/usr/bin/ffmpeg",
    ));
    build_media_router(MediaOriginState::new(dispatcher, None))
}

pub fn grpc_server_builder(pki: Option<&PkiFiles>) -> Result<Server> {
    let mut builder = Server::builder();
    if let Some(p) = pki {
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(&p.server_cert_pem, &p.server_key_pem))
            .client_ca_root(Certificate::from_pem(&p.ca_cert_pem));
        builder = builder.tls_config(tls)?;
    }
    Ok(builder)
}

pub fn control_server(svc: ControlService) -> NexusControlServer<ControlService> {
    NexusControlServer::new(svc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_proto::api::nexus_control_client::NexusControlClient;
    use nexus_proto::api::{
        ApplyRequest, DeleteSecretRequest, ListResourcesRequest, ListSecretsRequest, ManifestFile,
        PutSecretRequest, StatusRequest,
    };
    use tokio::net::TcpListener;
    use tonic::transport::{Channel, ClientTlsConfig};

    #[tokio::test]
    async fn mtls_grpc_end_to_end_apply_and_vault() {
        let dir = std::env::temp_dir().join("nexus_daemon_e2e_test");
        let _ = std::fs::remove_dir_all(&dir);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let cfg = DaemonConfig {
            node_id: 1,
            data_dir: dir.clone(),
            grpc_listen: addr,
            http_listen: None,
            insecure: false,
            bootstrap_self: true,
        };
        let (svc, pki) = init_control_service(&cfg).await.unwrap();
        let raft_handle = svc.raft.clone();
        let mut server = grpc_server_builder(pki.as_ref()).unwrap();

        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let srv_task = tokio::spawn(async move {
            let _ = server
                .add_service(control_server(svc))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = rx.await;
                })
                .await;
        });

        let pki_dir = dir.join("pki");
        let tls = ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(
                std::fs::read_to_string(pki_dir.join("ca.crt")).unwrap(),
            ))
            .identity(Identity::from_pem(
                std::fs::read_to_string(pki_dir.join("client.crt")).unwrap(),
                std::fs::read_to_string(pki_dir.join("client.key")).unwrap(),
            ));

        let channel = Channel::from_shared(format!("https://{addr}"))
            .unwrap()
            .tls_config(tls)
            .unwrap()
            .connect()
            .await
            .unwrap();
        let mut client = NexusControlClient::new(channel);

        // 1. Status check
        let st = client.get_status(StatusRequest {}).await.unwrap().into_inner();
        assert_eq!(st.node_id, 1);
        assert!(st.vault_unsealed);

        // 2. Put + list + delete encrypted secret
        let put = client
            .put_secret(PutSecretRequest {
                path: "providers/cloudflare_r2".into(),
                plaintext: b"r2-api-token".to_vec(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(put.vault_uri, "vault://providers/cloudflare_r2");
        assert!(put.raft_index >= 1);

        let secrets = client
            .list_secrets(ListSecretsRequest {})
            .await
            .unwrap()
            .into_inner();
        assert_eq!(secrets.paths, vec!["providers/cloudflare_r2"]);

        // 3. Apply example TOML manifests into Raft
        let examples_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let manifest_files = [
            "providers.toml",
            "offloads.toml",
            "workloads/media-stack.toml",
        ]
        .into_iter()
        .map(|rel| ManifestFile {
            path: rel.into(),
            toml_content: std::fs::read_to_string(examples_root.join(rel)).unwrap(),
        })
        .collect();

        let applied = client
            .apply_manifests(ApplyRequest {
                files: manifest_files,
                dry_run: false,
            })
            .await
            .unwrap()
            .into_inner();
        assert!(applied.applied);
        assert_eq!(applied.providers_count, 4);
        assert_eq!(applied.offloads_count, 5);
        assert_eq!(applied.workloads_count, 4);

        let listed = client
            .list_resources(ListResourcesRequest {})
            .await
            .unwrap()
            .into_inner();
        assert!(listed.providers.contains(&"cloudflare_r2".to_string()));
        assert!(listed.workloads.contains(&"prod_k8s".to_string()));

        let del = client
            .delete_secret(DeleteSecretRequest {
                path: "providers/cloudflare_r2".into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert!(del.deleted);

        let _ = tx.send(());
        let _ = srv_task.await;
        raft_handle.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn three_node_ha_raft_cluster_replicates_secrets_and_manifests() {
        use nexus_proto::api::{JoinClusterRequest, ListClusterNodesRequest};

        let base_dir = std::env::temp_dir().join("nexus_3node_ha_test");
        let _ = std::fs::remove_dir_all(&base_dir);

        let mut addrs = Vec::new();
        let mut rafts = Vec::new();
        let mut shutdowns = Vec::new();

        for node_id in 1..=3_u64 {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            addrs.push(addr);

            let cfg = DaemonConfig {
                node_id,
                data_dir: base_dir.join(format!("node-{node_id}")),
                grpc_listen: addr,
                http_listen: None,
                insecure: true,
                bootstrap_self: node_id == 1,
            };
            let (svc, pki) = init_control_service(&cfg).await.unwrap();
            let raft_svc = svc.raft.rpc_server();
            rafts.push(svc.raft.clone());
            let mut server = grpc_server_builder(pki.as_ref()).unwrap();

            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            shutdowns.push(tx);
            let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
            tokio::spawn(async move {
                let _ = server
                    .add_service(control_server(svc))
                    .add_service(raft_svc)
                    .serve_with_incoming_shutdown(incoming, async {
                        let _ = rx.await;
                    })
                    .await;
            });
        }

        let mut leader_client = NexusControlClient::connect(format!("http://{}", addrs[0]))
            .await
            .unwrap();

        // Join nodes 2 and 3 to node 1 (seed leader)
        for (offset, peer_addr) in addrs[1..].iter().enumerate() {
            let join = leader_client
                .join_cluster(JoinClusterRequest {
                    node_id: (offset + 2) as u64,
                    addr: peer_addr.to_string(),
                })
                .await
                .unwrap()
                .into_inner();
            assert!(join.joined);
            assert_eq!(join.leader_id, 1);
        }

        let nodes = leader_client
            .list_cluster_nodes(ListClusterNodesRequest {})
            .await
            .unwrap()
            .into_inner();
        assert_eq!(nodes.nodes.len(), 3);
        assert!(nodes.nodes.iter().all(|n| n.is_voter));

        // Commit secret on leader -> replicated automatically to followers 2 & 3
        leader_client
            .put_secret(PutSecretRequest {
                path: "providers/r2".into(),
                plaintext: b"ha-secret".to_vec(),
            })
            .await
            .unwrap();

        // Wait briefly for Raft log apply on followers
        for _ in 0..30 {
            if rafts[1].state().secrets.contains_key("providers/r2")
                && rafts[2].state().secrets.contains_key("providers/r2")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(rafts[1].state().secrets.contains_key("providers/r2"));
        assert!(rafts[2].state().secrets.contains_key("providers/r2"));

        for tx in shutdowns {
            let _ = tx.send(());
        }
        for r in rafts {
            r.shutdown().await;
        }
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn workload_lifecycle_list_inspect_and_dry_run_over_grpc() {
        use nexus_proto::api::{
            GetWorkloadLogsRequest, InspectWorkloadRequest, ListWorkloadsRequest,
            StartWorkloadRequest,
        };

        let base_dir = std::env::temp_dir().join("nexus_workload_lifecycle_test");
        let _ = std::fs::remove_dir_all(&base_dir);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg = DaemonConfig {
            node_id: 1,
            data_dir: base_dir.clone(),
            grpc_listen: addr,
            http_listen: None,
            insecure: true,
            bootstrap_self: true,
        };
        let (svc, _) = init_control_service(&cfg).await.unwrap();
        let raft = svc.raft.clone();
        let mut server = grpc_server_builder(None).unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        tokio::spawn(async move {
            let _ = server
                .add_service(control_server(svc))
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = rx.await;
                })
                .await;
        });

        let mut client = NexusControlClient::connect(format!("http://{addr}"))
            .await
            .unwrap();

        let workloads_toml = r#"
schema_version = "v1"

[workload.app_vm]
kind = "vm"
vmm = "cloud_hypervisor"
image = "debian-12-cloud"
network = "sdn.default"
dns_name = "app.vm.nexus"

[workload.app_vm.resources]
vcpus = 2
memory = "4GiB"

[workload.media_ct]
kind = "lxc"
template = "debian-12"
unprivileged = true
network = "sdn.default"
dns_name = "media.ct.nexus"

[workload.media_ct.resources]
vcpus = 2
memory = "2GiB"
"#;

        let applied = client
            .apply_manifests(ApplyRequest {
                files: vec![ManifestFile {
                    path: "workloads.toml".into(),
                    toml_content: workloads_toml.into(),
                }],
                dry_run: false,
            })
            .await
            .unwrap()
            .into_inner();
        assert!(applied.applied);
        assert_eq!(applied.workloads_count, 2);

        let all = client
            .list_workloads(ListWorkloadsRequest {
                kind_filter: String::new(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(all.workloads.len(), 2);

        let vms = client
            .list_workloads(ListWorkloadsRequest {
                kind_filter: "vm".into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(vms.workloads.len(), 1);
        assert_eq!(vms.workloads[0].id, "app_vm");

        let inspected = client
            .inspect_workload(InspectWorkloadRequest {
                id: "media_ct".into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert!(inspected.config_preview.contains("lxc.uts.name = media_ct"));
        assert!(inspected.config_preview.contains("lxc.idmap = u 0 100000 65536"));

        let dry = client
            .start_workload(StartWorkloadRequest {
                id: "app_vm".into(),
                dry_run: true,
            })
            .await
            .unwrap()
            .into_inner();
        let w = dry.workload.unwrap();
        assert!(w.command_line.starts_with("cloud-hypervisor "));
        assert!(w.ip.starts_with("10.88.0."));
        assert!(w.message.contains("Dry run"));

        let logs = client
            .get_workload_logs(GetWorkloadLogsRequest {
                id: "app_vm".into(),
                tail_lines: 50,
            })
            .await
            .unwrap()
            .into_inner();
        assert!(logs.logs.is_empty());

        let _ = tx.send(());
        raft.shutdown().await;
        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
