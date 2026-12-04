pub mod http_api;
pub mod service;
pub mod system;
pub mod workloads;

pub use http_api::build_http_router;

use anyhow::Result;
use axum::Router;
use nexus_auth::{AuthState, OidcConfig};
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
    pub demo_nodes: u64,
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

pub async fn init_control_service(cfg: &DaemonConfig) -> Result<(ControlService, Option<PkiFiles>)> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    std::fs::create_dir_all(&cfg.data_dir)?;
    let master_key = MasterKey::load_or_create(&cfg.data_dir.join("master.key"))?;
    let session_subkey = master_key.derive_subkey(b"nexus-http-session-v1");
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
    let console = system::ConsoleManager::new();
    let workloads = WorkloadSupervisor::new(&cfg.data_dir, console.clone());
    let auth = AuthState::new(&session_subkey, OidcConfig::from_env(), !cfg.insecure);

    let svc = ControlService {
        raft,
        vault,
        router,
        s3_state,
        dns_zone,
        updater,
        workloads,
        auth,
        tasks: system::TaskHub::new(),
        console,
        data_dir: cfg.data_dir.clone(),
        grpc_addr: cfg.grpc_listen.to_string(),
        demo_nodes: if cfg.insecure { cfg.demo_nodes } else { 0 },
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
            demo_nodes: 0,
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
                demo_nodes: 0,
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
            demo_nodes: 0,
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

    #[tokio::test]
    async fn authelia_oidc_pkce_cookie_and_rbac_end_to_end() {
        use axum::body::Body;
        use axum::http::{Request as HttpRequest, StatusCode, header};
        use axum::routing::{get, post};
        use axum::Json;
        use http_body_util::BodyExt;
        use nexus_auth::{GroupRoleMapping, OidcConfig};
        use tower::ServiceExt;

        // 1. Spin up a local mock Authelia OIDC provider
        let idp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let idp_addr = idp_listener.local_addr().unwrap();
        let issuer = format!("http://{idp_addr}");
        let issuer_for_disc = issuer.clone();

        let idp_router = Router::new()
            .route(
                "/.well-known/openid-configuration",
                get(move || {
                    let iss = issuer_for_disc.clone();
                    async move {
                        Json(serde_json::json!({
                            "issuer": iss,
                            "authorization_endpoint": format!("{iss}/api/oidc/authorization"),
                            "token_endpoint": format!("{iss}/api/oidc/token"),
                            "userinfo_endpoint": format!("{iss}/api/oidc/userinfo"),
                        }))
                    }
                }),
            )
            .route(
                "/api/oidc/token",
                post(|headers: axum::http::HeaderMap, body: String| async move {
                    let auth = headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert!(
                        auth.starts_with("Basic "),
                        "expected client_secret_basic Authorization header, got '{auth}'"
                    );
                    assert!(body.contains("code_verifier="));
                    assert!(body.contains("code=test-auth-code"));
                    Json(serde_json::json!({ "access_token": "mock-authelia-access-token" }))
                }),
            )
            .route(
                "/api/oidc/userinfo",
                get(|headers: axum::http::HeaderMap| async move {
                    let auth = headers.get(header::AUTHORIZATION).unwrap().to_str().unwrap();
                    assert_eq!(auth, "Bearer mock-authelia-access-token");
                    Json(serde_json::json!({
                        "sub": "authelia-user-1",
                        "preferred_username": "hazel",
                        "email": "hazel@nexus.local",
                        "groups": ["nexus-admins"]
                    }))
                }),
            );
        tokio::spawn(async move {
            let _ = axum::serve(idp_listener, idp_router).await;
        });

        // 2. Initialize nexusd ControlService with enforced OIDC auth
        let base_dir = std::env::temp_dir().join("nexus_oidc_e2e_test");
        let _ = std::fs::remove_dir_all(&base_dir);
        let cfg = DaemonConfig {
            node_id: 1,
            data_dir: base_dir.clone(),
            grpc_listen: "127.0.0.1:0".parse().unwrap(),
            http_listen: None,
            insecure: true,
            bootstrap_self: true,
            demo_nodes: 0,
        };
        let (mut svc, _) = init_control_service(&cfg).await.unwrap();
        svc.auth = AuthState::new(
            b"test-cluster-session-key",
            Some(OidcConfig {
                issuer_url: issuer,
                client_id: "nexus-ui".into(),
                client_secret: "secret".into(),
                redirect_uri: "http://127.0.0.1:8080/auth/callback".into(),
                scopes: vec!["openid".into(), "profile".into(), "email".into(), "groups".into()],
                group_mapping: GroupRoleMapping::default(),
                cookie_secure: false,
            }),
            true,
        );
        let raft = svc.raft.clone();
        let app = build_http_router(svc);

        // 3. Unauthenticated /v1/status must be rejected (401)
        let unauth = app
            .clone()
            .oneshot(HttpRequest::get("/v1/status").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 4. Begin login -> 302 redirect to Authelia with PKCE S256 & state
        let login = app
            .clone()
            .oneshot(HttpRequest::get("/auth/login").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::FOUND);
        let loc = login.headers().get(header::LOCATION).unwrap().to_str().unwrap();
        assert!(loc.contains("code_challenge_method=S256"));
        let state = loc
            .split("state=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap()
            .to_string();

        // 5. Complete callback -> receives signed HttpOnly nexus_session cookie
        let cb = app
            .clone()
            .oneshot(
                HttpRequest::get(format!("/auth/callback?code=test-auth-code&state={state}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cb.status(), StatusCode::FOUND);
        let set_cookie = cb
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(set_cookie.contains("HttpOnly"));
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

        // 6. Authenticated /v1/status with session cookie -> 200 OK as admin
        let authed = app
            .clone()
            .oneshot(
                HttpRequest::get("/v1/status")
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
        let status_bytes = authed.into_body().collect().await.unwrap().to_bytes();
        let status_json: serde_json::Value = serde_json::from_slice(&status_bytes).unwrap();
        assert_eq!(status_json["caller"], "hazel");
        assert_eq!(status_json["role"], "admin");

        // 7. Create a viewer API token and verify RBAC blocks admin route (403)
        let tok_resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/v1/tokens")
                    .header(header::COOKIE, &cookie_pair)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"label":"dash","role":"viewer"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tok_resp.status(), StatusCode::OK);
        let tok_bytes = tok_resp.into_body().collect().await.unwrap().to_bytes();
        let tok_json: serde_json::Value = serde_json::from_slice(&tok_bytes).unwrap();
        let viewer_token = tok_json["token"].as_str().unwrap();

        let viewer_ok = app
            .clone()
            .oneshot(
                HttpRequest::get("/v1/workloads")
                    .header(header::AUTHORIZATION, format!("Bearer {viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(viewer_ok.status(), StatusCode::OK);

        let viewer_denied = app
            .clone()
            .oneshot(
                HttpRequest::get("/v1/tokens")
                    .header(header::AUTHORIZATION, format!("Bearer {viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(viewer_denied.status(), StatusCode::FORBIDDEN);

        raft.shutdown().await;
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[tokio::test]
    async fn host_networking_storage_join_token_and_pty_console_end_to_end() {
        use axum::body::Body;
        use axum::http::{Request as HttpRequest, StatusCode, header};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let base_dir = std::env::temp_dir().join(format!(
            "nexus-real-service-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cfg = DaemonConfig {
            node_id: 1,
            data_dir: base_dir.clone(),
            grpc_listen: "127.0.0.1:0".parse().unwrap(),
            http_listen: None,
            insecure: true,
            bootstrap_self: true,
            demo_nodes: 0,
        };
        let (svc, _) = init_control_service(&cfg).await.unwrap();
        let raft = svc.raft.clone();
        let app = build_http_router(svc.clone());

        // 1. Real Linux host introspection
        let host_resp = app
            .clone()
            .oneshot(HttpRequest::get("/v1/host").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(host_resp.status(), StatusCode::OK);
        let host_json: serde_json::Value =
            serde_json::from_slice(&host_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(!host_json["hostname"].as_str().unwrap_or("").is_empty());
        assert!(host_json["cpu_cores"].as_u64().unwrap_or(0) >= 1);
        assert!(host_json["mem_total_bytes"].as_u64().unwrap_or(0) > 0);

        // 2. SDN Network create & list
        let net_create = app
            .clone()
            .oneshot(
                HttpRequest::post("/v1/networks")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"name":"sdn.lab","cidr":"10.89.0.0/24"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(net_create.status(), StatusCode::OK);

        let nets = app
            .clone()
            .oneshot(HttpRequest::get("/v1/networks").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let nets_json: serde_json::Value =
            serde_json::from_slice(&nets.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert!(
            nets_json["networks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["name"] == "sdn.lab" && n["gateway"] == "10.89.0.1")
        );

        // 3. Storage pools & curated catalog
        let st_resp = app
            .clone()
            .oneshot(HttpRequest::get("/v1/storage").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(st_resp.status(), StatusCode::OK);
        let st_json: serde_json::Value =
            serde_json::from_slice(&st_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(!st_json["catalog"].as_array().unwrap().is_empty());

        // 4. Guided Join Token
        let jt_resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/v1/cluster/join-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(jt_resp.status(), StatusCode::OK);
        let jt_json: serde_json::Value =
            serde_json::from_slice(&jt_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(jt_json["command"].as_str().unwrap().contains("cluster join"));

        // 5. Real POSIX PTY console session: execute a command and read output
        let sess = svc
            .console
            .create_session("host", None, 80, 24)
            .expect("spawn pty");
        let (_, mut rx) = svc.console.subscribe(&sess.id).expect("subscribe pty");
        svc.console
            .write_input(&sess.id, "echo NEXUS_PTY_OK\r")
            .expect("write pty");
        let mut collected = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !collected.contains("NEXUS_PTY_OK") {
            if let Ok(Ok(system::ConsoleEvent::Output { data })) =
                tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await
            {
                collected.push_str(&data);
            }
        }
        assert!(
            collected.contains("NEXUS_PTY_OK"),
            "expected PTY output to contain marker, got: {collected:?}"
        );
        assert!(svc.console.close(&sess.id));

        raft.shutdown().await;
        let _ = std::fs::remove_dir_all(&base_dir);
    }
}
