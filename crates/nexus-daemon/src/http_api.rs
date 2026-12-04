use crate::service::ControlService;
use crate::system::{
    ConsoleEvent, CreateConsoleRequest, HostSnapshot, SystemEvent, catalog_templates,
    configure_sso_files_and_start, control_host_service, probe_host_interfaces,
    probe_storage_pools, scan_local_images, spawn_component_install, spawn_image_pull,
};
use axum::body::Body;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures_util::SinkExt;
use futures_util::stream::{self, StreamExt};
use nexus_auth::{AuthErrorBody, Role, auth_router};
use nexus_vmm::cloud_init::CloudInitConfig;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;
use nexus_core::manifest::{
    BudgetExceededAction, CachePolicy, EvictionPolicy, LxcWorkload, MediaOffload, OciWorkload,
    OffloadHooks, OffloadRoute, Provider, Resources, RoutingMode, RoutingPolicy, S3Offload,
    S3Provider, VmWorkload, VmmKind, Workload, WriteMode,
};
use nexus_core::types::{ByteSize, Hostname, Identifier, MountMap, NetworkRef, ProviderRef, VaultUri};
use nexus_core::validate::{ConfigBundle, Severity};
use nexus_raft::StateCommand;
use nexus_updater::{ApplyOptions, QuorumContext, UpdateChannel};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

type ApiErr = (StatusCode, Json<AuthErrorBody>);

fn api_err(status: StatusCode, msg: impl Into<String>) -> ApiErr {
    (status, Json(AuthErrorBody { error: msg.into() }))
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
    caller: String,
    role: String,
}

#[derive(Serialize)]
struct HttpWorkload {
    id: String,
    kind: String,
    state: String,
    pid: u32,
    ip: String,
    dns_name: String,
    vcpus: u32,
    memory_bytes: u64,
    command_line: String,
    log_path: String,
    message: String,
}

#[derive(Serialize)]
struct HttpInspectWorkload {
    workload: HttpWorkload,
    config_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cloud_init: Option<CloudInitConfig>,
}

#[derive(Deserialize, Default)]
struct StartBody {
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize, Default)]
struct StopBody {
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize, Default)]
struct LogsQuery {
    #[serde(default = "default_tail")]
    tail: usize,
}

fn default_tail() -> usize {
    100
}

#[derive(Deserialize, Default)]
struct ApplyUpdateBody {
    #[serde(default)]
    nexus_only: bool,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    skip_snapshot: bool,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
struct CreateTokenBody {
    label: String,
    role: String,
}

#[derive(Deserialize)]
struct RollbackBody {
    snapshot_id: String,
}

#[derive(Deserialize)]
struct CreateWorkloadBody {
    id: String,
    kind: String, // "vm" | "lxc" | "oci"
    #[serde(default)]
    vmm: String, // "cloud_hypervisor" | "qemu"
    #[serde(default)]
    image: String,
    #[serde(default)]
    template: String,
    #[serde(default = "default_true")]
    unprivileged: bool,
    #[serde(default = "default_vcpus")]
    vcpus: u32,
    #[serde(default = "default_memory")]
    memory: String,
    #[serde(default = "default_network")]
    network: String,
    #[serde(default)]
    dns_name: String,
    #[serde(default)]
    cloud_init: Option<CloudInitConfig>,
}

#[derive(Deserialize)]
struct UpdateCloudInitBody {
    cloud_init: CloudInitConfig,
    #[serde(default)]
    reset_disk: bool,
    #[serde(default)]
    restart: bool,
}

fn default_true() -> bool {
    true
}
fn default_vcpus() -> u32 {
    2
}
fn default_memory() -> String {
    "2GiB".into()
}
fn default_network() -> String {
    "sdn.default".into()
}

#[derive(Deserialize)]
struct ImportComposeBody {
    yaml: String,
    #[serde(default = "default_network")]
    network: String,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
struct CreateProviderBody {
    id: String,
    endpoint: String,
    #[serde(default = "default_region")]
    region: String,
    #[serde(default)]
    access_key: String,
    #[serde(default)]
    secret_key: String,
    #[serde(default)]
    force_path_style: bool,
}

fn default_region() -> String {
    "auto".into()
}

#[derive(Deserialize)]
struct CreateOffloadBody {
    id: String,
    engine: String, // "s3" | "media"
    provider_id: String,
    #[serde(default)]
    bucket: String,
    #[serde(default)]
    listen_host: String,
    #[serde(default = "default_cache_size")]
    cache_size: String,
    #[serde(default = "default_mode")]
    mode: String,
    monthly_budget_usd: Option<f64>,
    max_egress_gb_month: Option<f64>,
    #[serde(default = "default_cap_action")]
    on_budget_exceeded: String,
}

fn default_cache_size() -> String {
    "100GiB".into()
}
fn default_mode() -> String {
    "tier".into()
}
fn default_cap_action() -> String {
    "fallback_local".into()
}

#[derive(Deserialize)]
struct PutSecretBody {
    path: String,
    value: String,
}

#[derive(Deserialize)]
struct JoinClusterBody {
    node_id: u64,
    addr: String,
}

#[derive(Deserialize)]
struct SetChannelBody {
    channel: String,
    #[serde(default)]
    repo_url: String,
}

#[derive(Deserialize)]
struct ManifestFileBody {
    path: String,
    toml_content: String,
}

#[derive(Deserialize)]
struct ApplyManifestsBody {
    files: Vec<ManifestFileBody>,
    #[serde(default)]
    dry_run: bool,
}

fn valid_secret_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

async fn http_create_workload(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateWorkloadBody>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let id = Identifier::parse(body.id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid workload ID: {e}")))?;
    let memory = ByteSize::parse(body.memory.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid memory size: {e}")))?;
    let network = NetworkRef::parse(body.network.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network: {e}")))?;
    let dns_name = if body.dns_name.trim().is_empty() {
        None
    } else {
        Some(
            Hostname::parse(body.dns_name.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid DNS name: {e}")))?,
        )
    };
    let resources = Resources {
        vcpus: body.vcpus.max(1),
        memory,
        gpu: None,
        pci_passthrough: Vec::new(),
    };

    let workload = match body.kind.trim().to_ascii_lowercase().as_str() {
        "vm" => {
            let vmm = if body.vmm.eq_ignore_ascii_case("qemu") {
                VmmKind::Qemu
            } else {
                VmmKind::CloudHypervisor
            };
            let image = if body.image.trim().is_empty() {
                "debian-12-cloud".into()
            } else {
                body.image.trim().to_string()
            };
            let cloud_init = body
                .cloud_init
                .filter(|c| c.is_active())
                .map(|c| c.to_manifest_map());
            Workload::Vm(VmWorkload {
                vmm,
                image,
                cloud_init,
                network,
                dns_name,
                resources,
                disks: Vec::new(),
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
            })
        }
        "lxc" => {
            let template = if body.template.trim().is_empty() {
                "debian-12".into()
            } else {
                body.template.trim().to_string()
            };
            Workload::Lxc(LxcWorkload {
                template,
                unprivileged: body.unprivileged,
                rootfs_size: Some(ByteSize::parse("20GiB").unwrap()),
                network,
                dns_name,
                resources,
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
            })
        }
        "oci" => {
            let image = body.image.trim();
            if image.is_empty() {
                return Err(api_err(StatusCode::BAD_REQUEST, "OCI container image is required"));
            }
            Workload::Oci(OciWorkload {
                image: image.to_string(),
                command: None,
                network,
                dns_name,
                resources,
                env: BTreeMap::new(),
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
                restart: Default::default(),
            })
        }
        other => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("unsupported workload kind '{other}' (expected vm, lxc, or oci)"),
            ));
        }
    };

    let mut st = svc.raft.state();
    st.workloads.insert(id.as_str().to_string(), workload.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

    let summary = svc
        .workloads
        .summary(id.as_str(), &workload)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.record_instant(
        "workload.create",
        format!("Create {} '{}'", summary.kind, summary.id),
        &summary.id,
        true,
        format!("Committed to Raft ({} vCPU)", summary.vcpus),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(to_http_workload(summary)))
}

async fn http_delete_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = svc.raft.state();
    let Some(wk) = st.workloads.remove(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let _ = svc.workloads.stop(&id, &wk, true).await;
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn http_import_compose(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ImportComposeBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let manifest = nexus_container::import_docker_compose_yaml(&body.yaml, &body.network)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let toml_preview = toml::to_string_pretty(&manifest)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let imported_ids: Vec<String> = manifest
        .workload
        .keys()
        .map(|k| k.as_str().to_string())
        .collect();

    if !body.dry_run {
        let mut st = svc.raft.state();
        for (k, w) in manifest.workload.iter() {
            st.workloads.insert(k.as_str().to_string(), w.clone());
        }
        svc.raft
            .commit(StateCommand::ApplyBundle {
                providers: st.providers,
                offloads: st.offloads,
                workloads: st.workloads,
            })
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let _ = svc.sync_live_engines(&svc.raft.state());
    }

    Ok(Json(serde_json::json!({
        "applied": !body.dry_run,
        "workloads": imported_ids,
        "toml": toml_preview,
    })))
}

async fn http_create_provider(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateProviderBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let id = Identifier::parse(body.id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid provider ID: {e}")))?;
    let endpoint = body.endpoint.trim();
    if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "endpoint must start with https:// or http://",
        ));
    }

    let secret_path = format!("providers/{}", id.as_str());
    if !body.access_key.trim().is_empty() && !body.secret_key.trim().is_empty() {
        let cred_json = serde_json::json!({
            "access_key_id": body.access_key.trim(),
            "secret_access_key": body.secret_key.trim(),
        })
        .to_string();
        let sealed = svc
            .vault
            .seal(&secret_path, cred_json.as_bytes())
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        svc.raft
            .commit(StateCommand::PutSecret {
                path: secret_path.clone(),
                sealed,
            })
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let provider = Provider::S3(S3Provider {
        endpoint: endpoint.to_string(),
        region: body.region.trim().to_string(),
        credentials: VaultUri::parse(format!("vault://{secret_path}"))
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?,
        force_path_style: body.force_path_style,
        pricing: None,
    });

    let mut st = svc.raft.state();
    st.providers.insert(id.as_str().to_string(), provider);
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

    Ok(Json(serde_json::json!({
        "id": id.as_str(),
        "vault_uri": format!("vault://{secret_path}"),
    })))
}

async fn http_delete_provider(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = svc.raft.state();
    if st.providers.remove(&id).is_none() {
        return Err(api_err(StatusCode::NOT_FOUND, format!("provider '{id}' not found")));
    }
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn http_create_offload(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateOffloadBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let id = Identifier::parse(body.id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid route ID: {e}")))?;
    let provider_ref = ProviderRef::parse(format!("provider.{}", body.provider_id.trim()))
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid provider ref: {e}")))?;
    let mode = match body.mode.trim().to_ascii_lowercase().as_str() {
        "pin" => RoutingMode::Pin,
        "failover" => RoutingMode::Failover,
        "spillover" => RoutingMode::Spillover,
        "lowest_latency" => RoutingMode::LowestLatency,
        "lowest_cost" => RoutingMode::LowestCost,
        _ => RoutingMode::Tier,
    };
    let on_budget_exceeded = match body.on_budget_exceeded.trim().to_ascii_lowercase().as_str() {
        "throttle" => BudgetExceededAction::Throttle,
        "reject" => BudgetExceededAction::Reject,
        "alert_only" => BudgetExceededAction::AlertOnly,
        _ => BudgetExceededAction::FallbackLocal,
    };

    let route = match body.engine.trim().to_ascii_lowercase().as_str() {
        "media" => OffloadRoute::Media(MediaOffload {
            listen_rtmp: Some("0.0.0.0:1935".into()),
            listen_srt: None,
            listen_whip: None,
            listen_http: Some("0.0.0.0:8081".into()),
            enable_ffmpeg_shim: true,
            hw_accel: Default::default(),
            segment_storage: None,
            policy: RoutingPolicy {
                mode: RoutingMode::Spillover,
                primary: Some(ProviderRef::parse("local.gpu0").unwrap()),
                secondary: Some(provider_ref),
                backends: None,
                hot_backend: None,
                cold_backend: None,
                spillover_when: Some("local.gpu.util > 80%".into()),
                policy_plugin: None,
                monthly_budget_usd: body.monthly_budget_usd,
                max_egress_gb_month: body.max_egress_gb_month,
                on_budget_exceeded,
            },
        }),
        _ => {
            let bucket = if body.bucket.trim().is_empty() {
                id.as_str().to_string()
            } else {
                body.bucket.trim().to_string()
            };
            let listen_host = Hostname::parse(if body.listen_host.trim().is_empty() {
                "s3.offload.nexus"
            } else {
                body.listen_host.trim()
            })
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid listen_host: {e}")))?;
            let max_size = ByteSize::parse(body.cache_size.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid cache size: {e}")))?;
            OffloadRoute::S3(S3Offload {
                listen_host,
                bucket,
                key_prefix: None,
                client_encryption: true,
                cache: Some(CachePolicy {
                    local_pool: Identifier::parse("nvme_fast").unwrap(),
                    max_size,
                    eviction: EvictionPolicy::Lru,
                    write_mode: WriteMode::WriteBack,
                }),
                policy: RoutingPolicy {
                    mode,
                    primary: None,
                    secondary: None,
                    backends: None,
                    hot_backend: Some(ProviderRef::parse("local").unwrap()),
                    cold_backend: Some(provider_ref),
                    spillover_when: None,
                    policy_plugin: None,
                    monthly_budget_usd: body.monthly_budget_usd,
                    max_egress_gb_month: body.max_egress_gb_month,
                    on_budget_exceeded,
                },
            })
        }
    };

    let mut st = svc.raft.state();
    if !st.providers.contains_key(body.provider_id.trim()) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("provider '{}' does not exist; create it first", body.provider_id),
        ));
    }
    st.offloads.insert(id.as_str().to_string(), route);
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    svc.tasks.record_instant(
        "offload.create",
        format!("Create offload route '{}'", id.as_str()),
        id.as_str(),
        true,
        "Committed route and hot-reloaded offload router",
    );
    svc.tasks.notify_state_changed("offloads");

    Ok(Json(serde_json::json!({ "id": id.as_str(), "created": true })))
}

async fn http_delete_offload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = svc.raft.state();
    if st.offloads.remove(&id).is_none() {
        return Err(api_err(StatusCode::NOT_FOUND, format!("offload route '{id}' not found")));
    }
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn http_list_secrets(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let paths: Vec<String> = svc.raft.state().secrets.keys().cloned().collect();
    Ok(Json(serde_json::json!({ "paths": paths })))
}

async fn http_put_secret(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<PutSecretBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let path = body.path.trim().trim_start_matches("vault://");
    if !valid_secret_path(path) {
        return Err(api_err(StatusCode::BAD_REQUEST, format!("invalid secret path '{path}'")));
    }
    let sealed = svc
        .vault
        .seal(path, body.value.as_bytes())
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let (raft_index, _) = svc
        .raft
        .commit(StateCommand::PutSecret {
            path: path.to_string(),
            sealed,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({
        "vault_uri": format!("vault://{path}"),
        "raft_index": raft_index,
    })))
}

async fn http_delete_secret(
    State(svc): State<ControlService>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if !valid_secret_path(&path) {
        return Err(api_err(StatusCode::BAD_REQUEST, format!("invalid secret path '{path}'")));
    }
    svc.raft
        .commit(StateCommand::DeleteSecret { path: path.clone() })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "deleted": true, "path": path })))
}

async fn http_join_cluster(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<JoinClusterBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.raft
        .add_voter(body.node_id, body.addr.trim().to_string())
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "joined": true,
        "node_id": body.node_id,
        "leader_id": svc.raft.status().leader_id.unwrap_or(0),
    })))
}

async fn http_set_channel(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<SetChannelBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let ch: UpdateChannel = body
        .channel
        .parse()
        .map_err(|e: nexus_updater::UpdaterError| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let repo_url = (!body.repo_url.trim().is_empty()).then_some(body.repo_url);
    let cfg = svc
        .updater
        .set_channel(ch, repo_url)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "channel": cfg.channel.as_str(),
        "repo_url": cfg.repo_url,
    })))
}

async fn http_apply_manifests(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ApplyManifestsBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let files: Vec<(PathBuf, String)> = body
        .files
        .into_iter()
        .map(|f| (PathBuf::from(f.path), f.toml_content))
        .collect();
    let bundle = ConfigBundle::load_in_memory(&files)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let report = bundle.validate();
    let diagnostics: Vec<_> = report
        .diagnostics
        .iter()
        .map(|d| {
            serde_json::json!({
                "severity": match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                },
                "file": d.file.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                "subject": d.subject,
                "message": d.message,
            })
        })
        .collect();

    if !report.is_ok() || body.dry_run {
        return Ok(Json(serde_json::json!({
            "applied": false,
            "ok": report.is_ok(),
            "diagnostics": diagnostics,
            "providers": bundle.providers.len(),
            "offloads": bundle.offloads.len(),
            "workloads": bundle.workloads.len(),
        })));
    }

    let providers = bundle
        .providers
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();
    let offloads = bundle
        .offloads
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();
    let workloads = bundle
        .workloads
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();

    let (raft_index, _) = svc
        .raft
        .commit(StateCommand::ApplyBundle {
            providers,
            offloads,
            workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

    Ok(Json(serde_json::json!({
        "applied": true,
        "ok": true,
        "raft_index": raft_index,
        "diagnostics": diagnostics,
    })))
}

async fn http_telemetry(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = svc.router.telemetry_snapshot();
    Ok(Json(serde_json::json!({
        "cpu_util": snap.local_cpu_util,
        "ram_util": snap.local_ram_util,
        "disk_util": snap.local_disk_util,
        "gpu_util": snap.local_gpu_util,
        "gpu_sessions": snap.local_gpu_sessions,
    })))
}

async fn http_offloads(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let st = svc.raft.state();
    let providers: Vec<_> = st
        .providers
        .iter()
        .map(|(id, p)| {
            let (kind, target) = match p {
                Provider::S3(s) => ("s3", s.endpoint.clone()),
                Provider::NexusWorker(w) => ("nexus_worker", w.tunnel_id.clone()),
                Provider::Provisioner(p) => ("provisioner", p.driver.as_str().into()),
                Provider::Serverless(s) => (
                    "serverless",
                    s.endpoint.clone().unwrap_or_else(|| s.driver.as_str().into()),
                ),
            };
            serde_json::json!({ "id": id, "kind": kind, "target": target })
        })
        .collect();

    let routes: Vec<_> = st
        .offloads
        .iter()
        .map(|(id, r)| {
            let engine = r.engine_name();
            let policy = match r {
                OffloadRoute::S3(v) => Some(&v.policy),
                OffloadRoute::StorageBlock(v) => Some(&v.policy),
                OffloadRoute::StorageFile(v) => Some(&v.policy),
                OffloadRoute::Media(v) => Some(&v.policy),
                OffloadRoute::HttpEdge(v) => v.policy.as_ref(),
            };
            let usage = svc.router.route_usage(id);
            serde_json::json!({
                "id": id,
                "engine": engine,
                "mode": policy.map(|p| format!("{:?}", p.mode).to_lowercase()).unwrap_or_else(|| "pin".into()),
                "monthly_spend_usd": usage.spend_usd,
                "monthly_budget_usd": policy.and_then(|p| p.monthly_budget_usd),
                "monthly_egress_gb": usage.egress_gb(),
                "max_egress_gb_month": policy.and_then(|p| p.max_egress_gb_month),
                "requests": usage.requests,
                "on_budget_exceeded": policy
                    .map(|p| format!("{:?}", p.on_budget_exceeded).to_lowercase())
                    .unwrap_or_else(|| "fallback_local".into()),
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "providers": providers,
        "routes": routes,
    })))
}

async fn http_rollback_update(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<RollbackBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let res = svc
        .updater
        .rollback_snapshot(&body.snapshot_id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_health() -> &'static str {
    "ok\n"
}

async fn http_status(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<HttpStatus>, ApiErr> {
    let user = svc.auth.authorize(&headers, Role::Viewer)?;
    let rs = svc.raft.status();
    let st = svc.raft.state();
    Ok(Json(HttpStatus {
        node_id: rs.node_id,
        raft_role: rs.role,
        raft_term: rs.current_term,
        last_applied_index: rs.last_applied_index,
        providers: st.providers.len(),
        offloads: st.offloads.len(),
        workloads: st.workloads.len(),
        secrets: st.secrets.len(),
        caller: user.username,
        role: user.role.as_str().into(),
    }))
}

async fn http_cluster_nodes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (leader, members) = svc.cluster_members();
    let nodes: Vec<_> = members
        .into_iter()
        .map(|m| {
            serde_json::json!({
                "node_id": m.node_id,
                "addr": m.addr,
                "is_voter": m.is_voter,
                "is_leader": m.is_leader,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "leader_id": leader.unwrap_or(0),
        "nodes": nodes,
    })))
}

async fn http_list_workloads(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<Vec<HttpWorkload>>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let st = svc.raft.state();
    let list = svc
        .workloads
        .list(&st.workloads)
        .into_iter()
        .map(to_http_workload)
        .collect();
    Ok(Json(list))
}

async fn http_inspect_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<HttpInspectWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let summary = svc
        .workloads
        .summary(&id, &wk)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let config_preview = summary.config_preview.clone();
    let cloud_init = match &wk {
        Workload::Vm(vm) => Some(
            vm.cloud_init
                .as_ref()
                .map(CloudInitConfig::from_manifest_map)
                .unwrap_or_default(),
        ),
        _ => None,
    };
    Ok(Json(HttpInspectWorkload {
        workload: to_http_workload(summary),
        config_preview,
        cloud_init,
    }))
}

async fn http_update_cloud_init(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateCloudInitBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let mut st = svc.raft.state();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let Workload::Vm(vm) = wk else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "cloud-init is only supported on VM workloads",
        ));
    };

    vm.cloud_init = if body.cloud_init.is_active() {
        Some(body.cloud_init.to_manifest_map())
    } else {
        None
    };
    let updated_wk = wk.clone();

    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if body.reset_disk || body.restart {
        let _ = svc.workloads.stop(&id, &updated_wk, false).await;
    }
    if body.reset_disk {
        svc.workloads.reset_vm_disk(&id);
    }
    if body.restart {
        svc.workloads
            .start(&id, &updated_wk, &svc.dns_zone, false)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    }

    let msg = if body.reset_disk && body.restart {
        format!("Saved cloud-init, reset VM disk, and rebooted '{id}'")
    } else if body.restart {
        format!("Saved cloud-init seed ISO and restarted '{id}'")
    } else {
        format!("Saved cloud-init configuration for '{id}'")
    };
    svc.tasks.record_instant(
        "workload.cloud_init",
        format!("Update cloud-init on '{id}'"),
        &id,
        true,
        &msg,
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_workload_logs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let logs = svc
        .workloads
        .tail_logs(&id, q.tail)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "id": id, "logs": logs })))
}

async fn http_start_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<StartBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let dry_run = body.map(|b| b.dry_run).unwrap_or(false);
    let summary = match svc.workloads.start(&id, &wk, &svc.dns_zone, dry_run).await {
        Ok(s) => {
            svc.tasks.record_instant(
                "workload.start",
                format!("Start workload '{id}'"),
                &id,
                true,
                if s.message.is_empty() {
                    format!("State: {} (IP {})", s.state.as_str(), s.ip)
                } else {
                    s.message.clone()
                },
            );
            svc.tasks.notify_state_changed("workloads");
            s
        }
        Err(e) => {
            svc.tasks.record_instant(
                "workload.start",
                format!("Start workload '{id}'"),
                &id,
                false,
                &e,
            );
            return Err(api_err(StatusCode::PRECONDITION_FAILED, e));
        }
    };
    Ok(Json(to_http_workload(summary)))
}

async fn http_stop_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<StopBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let force = body.map(|b| b.force).unwrap_or(false);
    let summary = svc
        .workloads
        .stop(&id, &wk, force)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.stop",
        format!("Stop workload '{id}'"),
        &id,
        true,
        format!("Workload '{id}' stopped"),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(to_http_workload(summary)))
}

async fn http_restart_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let _ = svc.workloads.stop(&id, &wk, false).await;
    let summary = svc
        .workloads
        .start(&id, &wk, &svc.dns_zone, false)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.restart",
        format!("Restart workload '{id}'"),
        &id,
        true,
        format!("Workload '{id}' restarted"),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(to_http_workload(summary)))
}

async fn http_check_updates(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let res = svc
        .updater
        .check_updates()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_apply_updates(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    body: Option<Json<ApplyUpdateBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let opts = body.map(|b| b.0).unwrap_or_default();
    let (leader_id, members) = svc.raft.members();
    let total_voters = members.iter().filter(|m| m.is_voter).count().max(1);
    let is_leader = leader_id == Some(svc.raft.status().node_id);
    let res = svc
        .updater
        .apply_updates(
            ApplyOptions {
                nexus_only: opts.nexus_only,
                dry_run: opts.dry_run,
                skip_snapshot: opts.skip_snapshot,
                force: opts.force,
            },
            QuorumContext {
                total_voters,
                is_leader,
            },
        )
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_list_snapshots(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snaps = svc
        .updater
        .list_snapshots()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::json!({ "snapshots": snaps })))
}

async fn http_list_tokens(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    Ok(Json(serde_json::json!({ "tokens": svc.auth.tokens.list() })))
}

async fn http_create_token(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateTokenBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let role: Role = body
        .role
        .parse()
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let (token, record) = svc.auth.tokens.create(body.label, role);
    Ok(Json(serde_json::json!({
        "token": token,
        "record": record,
    })))
}

async fn http_delete_token(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let revoked = svc.auth.tokens.revoke(&id);
    Ok(Json(serde_json::json!({ "revoked": revoked })))
}

fn to_http_workload(s: crate::workloads::WorkloadSummary) -> HttpWorkload {
    HttpWorkload {
        id: s.id,
        kind: s.kind,
        state: s.state.as_str().into(),
        pid: s.pid,
        ip: s.ip,
        dns_name: s.dns_name,
        vcpus: s.vcpus,
        memory_bytes: s.memory_bytes,
        command_line: s.command_line,
        log_path: s.log_path,
        message: s.message,
    }
}

fn resolve_web_root() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("NEXUS_WEB_DIR").map(PathBuf::from),
        Some(PathBuf::from("web/dist")),
        Some(PathBuf::from("/usr/share/nexus/web")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.join("index.html").is_file())
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn serve_web_ui(uri: Uri) -> Response {
    let req_path = uri.path();
    if req_path.starts_with("/v1/") || req_path.starts_with("/auth/") {
        return api_err(StatusCode::NOT_FOUND, "endpoint not found").into_response();
    }
    let Some(root) = resolve_web_root() else {
        return (
            StatusCode::OK,
            [(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"))],
            "Nexus daemon is running. Build web UI with: npm run build --prefix web\n",
        )
            .into_response();
    };

    let rel = req_path.trim_start_matches('/');
    if rel.contains("..") || rel.contains('\\') {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let candidate = if rel.is_empty() {
        root.join("index.html")
    } else {
        let p = root.join(rel);
        if p.is_file() { p } else { root.join("index.html") }
    };

    match tokio::fs::read(&candidate).await {
        Ok(bytes) => {
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static(content_type_for(&candidate)),
            );
            let cache = if rel.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache));
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct CreateNetworkBody {
    name: String,
    cidr: String,
}

#[derive(Deserialize)]
struct PullImageBody {
    catalog_id: String,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct ConsoleInputBody {
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
}

#[derive(Deserialize)]
struct InstallComponentBody {
    component: String,
}

#[derive(Deserialize)]
struct BootstrapSsoBody {
    domain: String,
    #[serde(default = "default_admin_user")]
    admin_username: String,
    #[serde(default)]
    admin_email: String,
    admin_password: String,
}

fn default_admin_user() -> String {
    "admin".into()
}

async fn http_host(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<HostSnapshot>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = tokio::task::spawn_blocking(HostSnapshot::collect)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(snap))
}

async fn http_install_component(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<InstallComponentBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_component_install(svc.tasks.clone(), body.component)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

async fn http_control_service(
    State(svc): State<ControlService>,
    Path((name, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let msg = control_host_service(&svc.tasks, &name, &action)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_bootstrap_sso(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<BootstrapSsoBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if body.domain.trim().is_empty() || body.admin_password.len() < 8 {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "hostname/domain and an admin password (at least 8 characters) are required",
        ));
    }
    let url = configure_sso_files_and_start(
        body.domain.trim(),
        body.admin_username.trim(),
        body.admin_email.trim(),
        &body.admin_password,
    )
    .await
    .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "sso.bootstrap",
        format!("Configured HTTPS & Authelia SSO ({url})"),
        "authelia",
        true,
        format!("Caddy + Authelia active at {url}"),
    );
    svc.tasks.notify_state_changed("host");
    Ok(Json(serde_json::json!({
        "ok": true,
        "public_url": url,
        "message": format!("Caddy HTTPS & Authelia SSO configured and started for {url}. Restart nexusd via systemd to enforce OIDC.")
    })))
}

async fn http_list_tasks(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    Ok(Json(serde_json::json!({ "tasks": svc.tasks.list() })))
}

fn sse_no_buffer_headers() -> [(axum::http::header::HeaderName, HeaderValue); 2] {
    [
        (
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-transform"),
        ),
        (
            axum::http::header::HeaderName::from_static("x-accel-buffering"),
            HeaderValue::from_static("no"),
        ),
    ]
}

async fn http_events_sse(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let rx = svc.tasks.subscribe();
    let initial = stream::once(async {
        let payload = serde_json::to_string(&SystemEvent::Heartbeat {
            ts_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        })
        .unwrap_or_default();
        Ok::<SseEvent, Infallible>(SseEvent::default().event("message").data(payload))
    });
    let live = BroadcastStream::new(rx).filter_map(|msg| async move {
        let Ok(ev) = msg else { return None };
        let payload = serde_json::to_string(&ev).ok()?;
        Some(Ok::<SseEvent, Infallible>(
            SseEvent::default().event("message").data(payload),
        ))
    });
    let sse = Sse::new(initial.chain(live))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

async fn http_list_networks(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let pools = svc.workloads.ipam().snapshot();
    let networks: Vec<serde_json::Value> = pools
        .into_iter()
        .map(|(name, pool)| {
            let allocations: Vec<serde_json::Value> = pool
                .allocations()
                .into_iter()
                .map(|(owner, ip)| serde_json::json!({ "owner": owner, "ip": ip.to_string() }))
                .collect();
            serde_json::json!({
                "name": name,
                "cidr": pool.cidr(),
                "gateway": pool.gateway().to_string(),
                "prefix_len": pool.prefix_len(),
                "capacity": pool.capacity(),
                "allocated_count": allocations.len(),
                "allocations": allocations,
                "builtin": name == "sdn.default",
            })
        })
        .collect();

    let dns_records: Vec<serde_json::Value> = svc
        .dns_zone
        .snapshot()
        .into_iter()
        .map(|(fqdn, ip)| serde_json::json!({ "fqdn": fqdn, "ip": ip.to_string(), "kind": "A" }))
        .collect();

    let interfaces = tokio::task::spawn_blocking(probe_host_interfaces)
        .await
        .unwrap_or_default();

    Ok(Json(serde_json::json!({
        "networks": networks,
        "dns_records": dns_records,
        "offload_gateway": svc.dns_zone.offload_gateway().to_string(),
        "interfaces": interfaces,
    })))
}

async fn http_create_network(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateNetworkBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let raw_name = body.name.trim();
    let name = if raw_name.starts_with("sdn.") {
        raw_name.to_string()
    } else {
        format!("sdn.{raw_name}")
    };
    let _ = NetworkRef::parse(&name)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network name: {e}")))?;
    let gw = svc
        .workloads
        .ipam()
        .register_network(&name, body.cidr.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    svc.tasks.record_instant(
        "network.create",
        format!("Create SDN network '{name}'"),
        &name,
        true,
        format!("CIDR {} (gateway {gw})", body.cidr.trim()),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "name": name,
        "cidr": body.cidr.trim(),
        "gateway": gw.to_string(),
    })))
}

async fn http_delete_network(
    State(svc): State<ControlService>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if name == "sdn.default" {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "cannot delete built-in 'sdn.default' network",
        ));
    }
    let deleted = svc.workloads.ipam().remove_network(&name);
    if !deleted {
        return Err(api_err(StatusCode::NOT_FOUND, format!("network '{name}' not found")));
    }
    svc.tasks.record_instant(
        "network.delete",
        format!("Delete SDN network '{name}'"),
        &name,
        true,
        "Removed IPAM subnet pool",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "deleted": name })))
}

async fn http_storage(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let data_dir = svc.data_dir.clone();
    let (pools, local_images) = tokio::task::spawn_blocking(move || {
        (probe_storage_pools(), scan_local_images(&data_dir))
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let local_names: std::collections::BTreeSet<String> =
        local_images.iter().map(|i| i.name.clone()).collect();
    let mut catalog = catalog_templates();
    for item in &mut catalog {
        if local_names.contains(&item.filename) || local_names.contains(&item.id) {
            item.installed = true;
        }
    }

    Ok(Json(serde_json::json!({
        "pools": pools,
        "local_images": local_images,
        "catalog": catalog,
        "images_dir": svc.data_dir.join("images").display().to_string(),
    })))
}

async fn http_pull_image(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<PullImageBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let id = body.catalog_id.trim().to_string();
    if id.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "catalog_id or image name is required"));
    }
    let custom_url = if body.url.trim().is_empty() {
        None
    } else {
        Some(body.url.trim().to_string())
    };
    let task_id = spawn_image_pull(svc.data_dir.clone(), svc.tasks.clone(), id, custom_url);
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

async fn http_delete_image(
    State(svc): State<ControlService>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(api_err(StatusCode::BAD_REQUEST, "invalid image filename"));
    }
    let mut removed = false;
    for sub in ["images", "isos"] {
        let p = svc.data_dir.join(sub).join(&name);
        if p.is_file() {
            tokio::fs::remove_file(&p)
                .await
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            removed = true;
            break;
        }
    }
    if !removed {
        return Err(api_err(StatusCode::NOT_FOUND, format!("image '{name}' not found")));
    }
    svc.tasks.record_instant(
        "image.delete",
        format!("Delete local image '{name}'"),
        &name,
        true,
        "Removed image from local storage",
    );
    svc.tasks.notify_state_changed("storage");
    Ok(Json(serde_json::json!({ "deleted": name })))
}

async fn http_join_token(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (_, members) = svc.cluster_members();
    let next_id = members.iter().map(|m| m.node_id).max().unwrap_or(1) + 1;
    let label = format!("node-join-{next_id}");
    let (token, record) = svc.auth.tokens.create(label, Role::Admin);
    let leader_grpc = svc.grpc_addr.clone();
    let command = format!(
        "nexusctl --endpoint https://{leader_grpc} cluster join --node-id {next_id} --addr <NEW_NODE_IP>:50051 --token {token}"
    );
    svc.tasks.record_instant(
        "cluster.join_token",
        format!("Issued join token for node-{next_id}"),
        format!("node-{next_id}"),
        true,
        "Generated copyable cluster join command",
    );
    Ok(Json(serde_json::json!({
        "next_node_id": next_id,
        "leader_addr": leader_grpc,
        "token": token,
        "token_id": record.id,
        "command": command,
    })))
}

async fn http_workload_logs_stream(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let log_path = svc.workloads.logs_dir().join(format!("{id}.log"));
    let console_path = svc.data_dir.join("run").join("vmm").join(format!("{id}.console.log"));
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    tokio::spawn(async move {
        let mut last_log_len = 0usize;
        let mut last_con_len = 0usize;
        for _ in 0..3600 {
            if tx.is_closed() {
                break;
            }
            if let Ok(content) = tokio::fs::read_to_string(&log_path).await
                && content.len() > last_log_len
            {
                let delta = content[last_log_len..].to_string();
                last_log_len = content.len();
                if tx.send(delta).await.is_err() {
                    break;
                }
            }
            if let Ok(content) = tokio::fs::read_to_string(&console_path).await
                && content.len() > last_con_len
            {
                let delta = content[last_con_len..].to_string();
                last_con_len = content.len();
                if tx.send(delta).await.is_err() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    });
    let stream = tokio_stream::wrappers::ReceiverStream::new(rx).map(|chunk| {
        let payload = serde_json::json!({ "chunk": chunk }).to_string();
        Ok::<SseEvent, Infallible>(SseEvent::default().event("log").data(payload))
    });
    let sse = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

async fn http_list_console_sessions(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    Ok(Json(serde_json::json!({ "sessions": svc.console.list() })))
}

#[derive(Deserialize, Default)]
struct ConsoleStreamQuery {
    #[serde(default)]
    replay: Option<String>,
}

async fn http_create_console_session(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateConsoleRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let target = body.target.trim().to_string();
    let workload_kind = if let Some(wid) = target.strip_prefix("workload:") {
        svc.auth.authorize(&headers, Role::Operator)?;
        let state = svc.raft.state();
        let wk = state
            .workloads
            .get(wid)
            .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{wid}' not found")))?;
        Some(match wk {
            Workload::Vm(_) => "vm",
            Workload::Lxc(_) => "lxc",
            Workload::Oci(_) => "oci",
            Workload::Kubernetes(_) => "k8s",
        })
    } else {
        svc.auth.authorize(&headers, Role::Admin)?;
        None
    };

    let vmm_run_dir = svc.data_dir.join("run").join("vmm");
    let info = svc
        .console
        .create_session_in(&target, workload_kind, Some(&vmm_run_dir), body.cols, body.rows)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let scrollback = svc
        .console
        .subscribe(&info.id)
        .map(|(sb, _)| sb)
        .unwrap_or_default();
    svc.tasks.record_instant(
        "console.open",
        format!("Opened terminal ({})", info.target),
        &info.id,
        true,
        format!("Spawned {}", info.command),
    );
    Ok(Json(serde_json::json!({
        "session": info,
        "scrollback": scrollback,
    })))
}

async fn http_console_stream(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<ConsoleStreamQuery>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let (scrollback, rx) = svc
        .console
        .subscribe(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("console session '{id}' not found")))?;

    let should_replay = !matches!(
        q.replay.as_deref().map(str::trim),
        Some("0" | "false" | "FALSE" | "no")
    );
    let init = if !should_replay || scrollback.is_empty() {
        Vec::new()
    } else {
        vec![Ok::<SseEvent, Infallible>(
            SseEvent::default().event("output").data(
                serde_json::to_string(&ConsoleEvent::Output { data: scrollback })
                    .unwrap_or_default(),
            ),
        )]
    };

    let live = BroadcastStream::new(rx).filter_map(|msg| async move {
        let Ok(ev) = msg else { return None };
        let ev_name = match &ev {
            ConsoleEvent::Output { .. } => "output",
            ConsoleEvent::Exit { .. } => "exit",
        };
        let payload = serde_json::to_string(&ev).ok()?;
        Some(Ok::<SseEvent, Infallible>(
            SseEvent::default().event(ev_name).data(payload),
        ))
    });

    let sse = Sse::new(stream::iter(init).chain(live))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

async fn http_console_ws(
    ws: WebSocketUpgrade,
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<ConsoleStreamQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let (scrollback, rx) = svc
        .console
        .subscribe(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("console session '{id}' not found")))?;
    let should_replay = !matches!(
        q.replay.as_deref().map(str::trim),
        Some("0" | "false" | "FALSE" | "no")
    );
    let console = svc.console.clone();
    Ok(ws.on_upgrade(move |socket| {
        handle_console_ws(socket, console, id, should_replay, scrollback, rx)
    }))
}

async fn handle_console_ws(
    socket: WebSocket,
    console: crate::system::ConsoleManager,
    id: String,
    should_replay: bool,
    scrollback: String,
    mut rx: tokio::sync::broadcast::Receiver<ConsoleEvent>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    if should_replay && !scrollback.is_empty() && ws_tx.send(WsMessage::Text(scrollback.into())).await.is_err() {
        return;
    }

    let mut out_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ConsoleEvent::Output { data }) => {
                    if ws_tx.send(WsMessage::Text(data.into())).await.is_err() {
                        break;
                    }
                }
                Ok(ConsoleEvent::Exit { code }) => {
                    let _ = ws_tx
                        .send(WsMessage::Text(
                            format!("\r\n\x1b[38;2;232;196;158m[process exited with code {code}]\x1b[0m\r\n").into(),
                        ))
                        .await;
                    let _ = ws_tx.send(WsMessage::Close(None)).await;
                    break;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut in_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                WsMessage::Text(txt) => {
                    let s = txt.as_str();
                    if let Some(dim) = s.strip_prefix("\x00RESIZE:") {
                        if let Some((c, r)) = dim.split_once(',')
                            && let (Ok(cols), Ok(rows)) = (c.parse::<u16>(), r.parse::<u16>())
                        {
                            let _ = console.resize(&id, cols, rows);
                        }
                    } else if s == "\x00PING" {
                        // keepalive frame
                    } else if console.write_input(&id, s).is_err() {
                        break;
                    }
                }
                WsMessage::Binary(bytes) => {
                    let s = String::from_utf8_lossy(&bytes);
                    if console.write_input(&id, &s).is_err() {
                        break;
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut out_task => in_task.abort(),
        _ = &mut in_task => out_task.abort(),
    }
}

async fn http_console_input(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ConsoleInputBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    if let (Some(cols), Some(rows)) = (body.cols, body.rows) {
        svc.console
            .resize(&id, cols, rows)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    }
    if let Some(data) = body.data {
        svc.console
            .write_input(&id, &data)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_close_console_session(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let closed = svc.console.close(&id);
    Ok(Json(serde_json::json!({ "closed": closed })))
}

pub fn build_http_router(svc: ControlService) -> Router {
    let auth_routes = auth_router(svc.auth.clone());
    let api_routes = Router::new()
        .route("/healthz", get(http_health))
        .route("/v1/status", get(http_status))
        .route("/v1/host", get(http_host))
        .route("/v1/host/components/install", post(http_install_component))
        .route("/v1/host/services/{name}/{action}", post(http_control_service))
        .route("/v1/host/bootstrap-sso", post(http_bootstrap_sso))
        .route("/v1/tasks", get(http_list_tasks))
        .route("/v1/events", get(http_events_sse))
        .route("/v1/telemetry", get(http_telemetry))
        .route("/v1/networks", get(http_list_networks).post(http_create_network))
        .route("/v1/networks/{name}", delete(http_delete_network))
        .route("/v1/storage", get(http_storage))
        .route("/v1/images/pull", post(http_pull_image))
        .route("/v1/images/{name}", delete(http_delete_image))
        .route("/v1/offloads", get(http_offloads).post(http_create_offload))
        .route("/v1/offloads/{id}", delete(http_delete_offload))
        .route("/v1/providers", post(http_create_provider))
        .route("/v1/providers/{id}", delete(http_delete_provider))
        .route("/v1/cluster/nodes", get(http_cluster_nodes))
        .route("/v1/cluster/join", post(http_join_cluster))
        .route("/v1/cluster/join-token", post(http_join_token))
        .route("/v1/workloads", get(http_list_workloads).post(http_create_workload))
        .route("/v1/workloads/import-compose", post(http_import_compose))
        .route("/v1/workloads/{id}", delete(http_delete_workload))
        .route("/v1/workloads/{id}/inspect", get(http_inspect_workload))
        .route("/v1/workloads/{id}/cloud-init", put(http_update_cloud_init))
        .route("/v1/workloads/{id}/logs", get(http_workload_logs))
        .route("/v1/workloads/{id}/logs/stream", get(http_workload_logs_stream))
        .route("/v1/workloads/{id}/start", post(http_start_workload))
        .route("/v1/workloads/{id}/stop", post(http_stop_workload))
        .route("/v1/workloads/{id}/restart", post(http_restart_workload))
        .route("/v1/console/sessions", get(http_list_console_sessions).post(http_create_console_session))
        .route("/v1/console/sessions/{id}/stream", get(http_console_stream))
        .route("/v1/console/sessions/{id}/ws", get(http_console_ws))
        .route("/v1/console/sessions/{id}/input", post(http_console_input))
        .route("/v1/console/sessions/{id}", delete(http_close_console_session))
        .route("/v1/secrets", get(http_list_secrets).post(http_put_secret))
        .route("/v1/secrets/{*path}", delete(http_delete_secret))
        .route("/v1/manifests/apply", post(http_apply_manifests))
        .route("/v1/updates/check", get(http_check_updates))
        .route("/v1/updates/apply", post(http_apply_updates))
        .route("/v1/updates/channel", post(http_set_channel))
        .route("/v1/updates/snapshots", get(http_list_snapshots))
        .route("/v1/updates/rollback", post(http_rollback_update))
        .route("/v1/tokens", get(http_list_tokens).post(http_create_token))
        .route("/v1/tokens/{id}", delete(http_delete_token))
        .with_state(svc);

    api_routes.merge(auth_routes).fallback(serve_web_ui)
}
