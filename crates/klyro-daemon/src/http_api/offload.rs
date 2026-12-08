use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use klyro_auth::Role;
use klyro_core::manifest::{
    BudgetExceededAction, CachePolicy, EvictionPolicy, MediaOffload, OffloadRoute, Provider,
    RoutingMode, RoutingPolicy, S3Offload, S3Provider, WriteMode,
};
use klyro_core::types::{ByteSize, Hostname, Identifier, ProviderRef, VaultUri};
use klyro_raft::StateCommand;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CreateProviderBody {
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
pub(crate) struct CreateOffloadBody {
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

fn normalize_identifier(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace(' ', "-")
}

pub(crate) async fn http_create_provider(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateProviderBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let id = Identifier::parse(normalize_identifier(&body.id))
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid provider ID: {e}")))?;
    let endpoint = body.endpoint.trim().trim_end_matches('/');
    if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "endpoint must start with https:// or http://",
        ));
    }
    if endpoint.contains('<') || endpoint.contains('>') {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "replace placeholder text (like <account-id>) in the endpoint URL with your real endpoint",
        ));
    }

    let secret_path = format!("providers/{}", id.as_str());
    let has_access = !body.access_key.trim().is_empty();
    let has_secret = !body.secret_key.trim().is_empty();
    if has_access != has_secret {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "provide both Access Key ID and Secret Access Key, or leave both blank to keep existing Vault credentials",
        ));
    }
    if has_access && has_secret {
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
        pricing: Some(klyro_telemetry::default_pricing_for_endpoint(endpoint)),
    });

    let mut st = (*svc.raft.state()).clone();
    st.providers.insert(id.as_str().to_string(), provider);
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_offload_engines(&svc.raft.state());

    Ok(Json(serde_json::json!({
        "id": id.as_str(),
        "vault_uri": format!("vault://{secret_path}"),
    })))
}

pub(crate) async fn http_delete_provider(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = (*svc.raft.state()).clone();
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
    let _ = svc.sync_offload_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_create_offload(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateOffloadBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let id = Identifier::parse(normalize_identifier(&body.id))
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid route ID: {e}")))?;
    let provider_id = normalize_identifier(&body.provider_id);
    let provider_ref = ProviderRef::parse(format!("provider.{provider_id}"))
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
                "s3.offload.klyro"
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

    let mut st = (*svc.raft.state()).clone();
    if !st.providers.contains_key(&provider_id) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("provider '{provider_id}' does not exist; create it first"),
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
    if body.engine.trim().eq_ignore_ascii_case("s3") || body.engine.trim().is_empty() {
        let _ = super::offload_ops::ensure_route_s3_credentials(&svc, id.as_str(), false).await;
    }
    let _ = svc.sync_offload_engines(&svc.raft.state());
    if body.engine.trim().eq_ignore_ascii_case("s3") || body.engine.trim().is_empty() {
        let svc_bg = svc.clone();
        let route_bg = id.as_str().to_string();
        tokio::spawn(async move {
            let _ = crate::system::sample_route_storage(&svc_bg, &route_bg).await;
            svc_bg.tasks.notify_state_changed("offloads");
        });
    }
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

pub(crate) async fn http_delete_offload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = (*svc.raft.state()).clone();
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
    let _ = svc.sync_offload_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_telemetry(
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

pub(crate) async fn http_offloads(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let st = svc.raft.state();
    let providers: Vec<_> = st
        .providers
        .iter()
        .map(|(id, p)| {
            let (kind, target, region, force_path_style) = match p {
                Provider::S3(s) => (
                    "s3",
                    s.endpoint.clone(),
                    Some(s.region.clone()),
                    Some(s.force_path_style),
                ),
                Provider::KlyroWorker(w) => ("klyro_worker", w.tunnel_id.clone(), None, None),
                Provider::Provisioner(p) => ("provisioner", p.driver.as_str().into(), None, None),
                Provider::Serverless(s) => (
                    "serverless",
                    s.endpoint.clone().unwrap_or_else(|| s.driver.as_str().into()),
                    None,
                    None,
                ),
            };
            let health = svc.router.health().snapshot(&format!("provider.{id}"));
            serde_json::json!({
                "id": id,
                "kind": kind,
                "target": target,
                "region": region,
                "force_path_style": force_path_style,
                "health": health,
            })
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
            let (bucket, listen_host, client_encryption) = match r {
                OffloadRoute::S3(s) => (
                    Some(s.bucket.clone()),
                    Some(s.listen_host.as_str().to_string()),
                    Some(s.client_encryption),
                ),
                _ => (None, None, None),
            };
            let usage = svc.router.route_usage(id);
            let storage_rate = crate::system::storage_rate_for_route(&svc, id);
            let projected_monthly_storage_usd = usage.stored_gb() * storage_rate;
            serde_json::json!({
                "id": id,
                "engine": engine,
                "bucket": bucket,
                "listen_host": listen_host,
                "client_encryption": client_encryption,
                "mode": policy.map(|p| format!("{:?}", p.mode).to_lowercase()).unwrap_or_else(|| "pin".into()),
                "monthly_spend_usd": usage.spend_usd,
                "storage_spend_usd": usage.storage_spend_usd,
                "projected_monthly_storage_usd": projected_monthly_storage_usd,
                "stored_bytes": usage.stored_bytes,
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

    let cstats = svc.s3_state.cache.stats();
    Ok(Json(serde_json::json!({
        "month_key": svc.router.ledger().month_key(),
        "s3_gateway_endpoint": "http://s3.offload.klyro:9000",
        "cache": {
            "used_bytes": cstats.used_bytes,
            "max_bytes": cstats.max_bytes,
            "entries": cstats.entries,
            "hits": cstats.hits,
            "misses": cstats.misses,
        },
        "providers": providers,
        "routes": routes,
    })))
}

