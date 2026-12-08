use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use klyro_auth::Role;
use klyro_core::manifest::{OffloadRoute, Provider};
use klyro_engine_s3::{HttpS3Backend, S3Credentials};
use klyro_raft::StateCommand;
use serde::Deserialize;
use std::fs::File;
use std::io::Read;

#[derive(Deserialize, Default)]
pub(crate) struct ListObjectsQuery {
    #[serde(default)]
    prefix: String,
}

#[derive(Deserialize)]
pub(crate) struct UploadObjectBody {
    key: String,
    #[serde(default = "default_ct")]
    content_type: String,
    #[serde(default)]
    body_text: String,
}

fn default_ct() -> String {
    "text/plain; charset=utf-8".into()
}

fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    } else {
        let ts = crate::system::now_unix_ms().to_le_bytes();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ts[i % ts.len()] ^ (i as u8).wrapping_mul(37);
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Generate and seal local SigV4 S3 credentials for a route inside Vault + Raft.
pub(crate) async fn ensure_route_s3_credentials(
    svc: &ControlService,
    route_id: &str,
    force_rotate: bool,
) -> Result<S3Credentials, String> {
    let secret_path = format!("routes/{route_id}/s3_keys");
    if !force_rotate {
        let st = svc.raft.state();
        if let Some(sealed) = st.secrets.get(&secret_path) {
            if let Ok(raw) = svc.vault.unseal(&secret_path, sealed) {
                if let Ok(creds) = S3Credentials::parse_vault_bytes(&raw) {
                    return Ok(creds);
                }
            }
        }
    }

    let safe_prefix: String = route_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(10)
        .collect();
    let creds = S3Credentials {
        access_key_id: format!("nx_{safe_prefix}_{}", random_hex(6)),
        secret_access_key: random_hex(24),
    };
    let payload = serde_json::json!({
        "access_key_id": creds.access_key_id,
        "secret_access_key": creds.secret_access_key,
    })
    .to_string();
    let sealed = svc
        .vault
        .seal(&secret_path, payload.as_bytes())
        .map_err(|e| e.to_string())?;
    svc.raft
        .commit(StateCommand::PutSecret {
            path: secret_path,
            sealed,
        })
        .await
        .map_err(|e| e.to_string())?;
    let _ = svc.sync_offload_engines(&svc.raft.state());
    Ok(creds)
}

fn s3_bucket_for_route(svc: &ControlService, route_id: &str) -> Result<(String, String), ApiErr> {
    let st = svc.raft.state();
    match st.offloads.get(route_id) {
        Some(OffloadRoute::S3(s3)) => Ok((s3.bucket.clone(), s3.listen_host.as_str().to_string())),
        Some(_) => Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("route '{route_id}' is not an S3 offload route"),
        )),
        None => Err(api_err(
            StatusCode::NOT_FOUND,
            format!("offload route '{route_id}' not found"),
        )),
    }
}

pub(crate) async fn http_test_provider(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let st = svc.raft.state();
    let Some(prov) = st.providers.get(&id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("provider '{id}' not found"),
        ));
    };
    let Provider::S3(s3) = prov else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "live connectivity test is currently supported for S3-compatible providers",
        ));
    };
    let secret_path = s3
        .credentials
        .as_str()
        .strip_prefix("vault://")
        .unwrap_or(s3.credentials.as_str());
    let sealed = st.secrets.get(secret_path).ok_or_else(|| {
        api_err(
            StatusCode::PRECONDITION_FAILED,
            format!("credentials not found in Vault at {secret_path}"),
        )
    })?;
    let raw = svc
        .vault
        .unseal(secret_path, sealed)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let creds = S3Credentials::parse_vault_bytes(&raw)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    let client = HttpS3Backend::new(&s3.endpoint, &s3.region, creds, s3.force_path_style)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;

    let backend_key = format!("provider.{id}");
    match client.probe_connectivity().await {
        Ok(res) => {
            if res.ok {
                svc.router.health().record_success(&backend_key, res.latency_ms);
            } else {
                svc.router.health().record_failure(&backend_key);
            }
            svc.tasks.record_instant(
                "offload.test",
                format!("Test provider '{id}'"),
                &id,
                res.ok,
                &res.message,
            );
            Ok(Json(serde_json::to_value(res).unwrap_or_default()))
        }
        Err(e) => {
            svc.router.health().record_failure(&backend_key);
            let msg = e.to_string();
            svc.tasks.record_instant(
                "offload.test",
                format!("Test provider '{id}'"),
                &id,
                false,
                &msg,
            );
            Err(api_err(StatusCode::BAD_GATEWAY, msg))
        }
    }
}

pub(crate) async fn http_get_offload_credentials(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (bucket, listen_host) = s3_bucket_for_route(&svc, &id)?;
    let creds = ensure_route_s3_credentials(&svc, &id, false)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({
        "route_id": id,
        "endpoint": format!("http://{listen_host}:9000"),
        "sdn_ip_endpoint": "http://10.88.0.1:9000",
        "bucket": bucket,
        "region": "klyro",
        "force_path_style": true,
        "access_key_id": creds.access_key_id,
        "secret_access_key": creds.secret_access_key,
    })))
}

pub(crate) async fn http_rotate_offload_credentials(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (bucket, listen_host) = s3_bucket_for_route(&svc, &id)?;
    let creds = ensure_route_s3_credentials(&svc, &id, true)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.record_instant(
        "offload.keys",
        format!("Rotated local S3 keys for '{id}'"),
        &id,
        true,
        "Generated new per-route SigV4 credentials in Vault",
    );
    Ok(Json(serde_json::json!({
        "route_id": id,
        "endpoint": format!("http://{listen_host}:9000"),
        "sdn_ip_endpoint": "http://10.88.0.1:9000",
        "bucket": bucket,
        "region": "klyro",
        "force_path_style": true,
        "access_key_id": creds.access_key_id,
        "secret_access_key": creds.secret_access_key,
    })))
}

pub(crate) async fn http_list_offload_objects(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<ListObjectsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (bucket, _) = s3_bucket_for_route(&svc, &id)?;
    let objects = svc
        .s3_state
        .list_bucket_entries(&bucket, &q.prefix)
        .await
        .map_err(|(st, _, msg)| api_err(st, msg))?;
    if q.prefix.trim().is_empty() {
        let total_bytes: u64 = objects.iter().map(|o| o.size).sum();
        let rate = crate::system::storage_rate_for_route(&svc, &id);
        svc.router.ledger().record_storage_sample(
            &id,
            total_bytes,
            rate,
            crate::system::now_unix_ms(),
        );
    }
    let stats = svc.s3_state.cache.stats();
    Ok(Json(serde_json::json!({
        "route_id": id,
        "bucket": bucket,
        "objects": objects,
        "cache": {
            "used_bytes": stats.used_bytes,
            "max_bytes": stats.max_bytes,
            "entries": stats.entries,
            "hits": stats.hits,
            "misses": stats.misses,
        }
    })))
}

pub(crate) async fn http_upload_offload_object(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UploadObjectBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (bucket, _) = s3_bucket_for_route(&svc, &id)?;
    let key = body.key.trim().trim_start_matches('/');
    if key.is_empty() || key.contains("..") {
        return Err(api_err(StatusCode::BAD_REQUEST, "valid object key is required"));
    }
    let bytes = body.body_text.into_bytes();
    let size = bytes.len();
    let (etag, backend) = svc
        .s3_state
        .put_bucket_object(&bucket, key, body.content_type, bytes)
        .await
        .map_err(|(st, _, msg)| api_err(st, msg))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "bucket": bucket,
        "key": key,
        "size": size,
        "etag": etag,
        "backend": backend,
    })))
}

pub(crate) async fn http_download_offload_object(
    State(svc): State<ControlService>,
    Path((id, key)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (bucket, _) = s3_bucket_for_route(&svc, &id)?;
    let obj = svc
        .s3_state
        .get_bucket_object(&bucket, key.trim_start_matches('/'))
        .await
        .map_err(|(st, _, msg)| api_err(st, msg))?;
    let mut resp = (StatusCode::OK, obj.bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&obj.content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert("x-klyro-cache", HeaderValue::from_static(obj.cache_status));
    if let Ok(v) = HeaderValue::from_str(&obj.backend) {
        h.insert("x-klyro-backend", v);
    }
    Ok(resp)
}

pub(crate) async fn http_delete_offload_object(
    State(svc): State<ControlService>,
    Path((id, key)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (bucket, _) = s3_bucket_for_route(&svc, &id)?;
    svc.s3_state
        .delete_bucket_object(&bucket, key.trim_start_matches('/'))
        .await
        .map_err(|(st, _, msg)| api_err(st, msg))?;
    Ok(Json(serde_json::json!({ "deleted": true, "key": key })))
}

pub(crate) async fn http_clear_offload_cache(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (bucket, _) = s3_bucket_for_route(&svc, &id)?;
    let cleared = svc.s3_state.cache.clear_bucket(&bucket);
    svc.tasks.record_instant(
        "offload.cache",
        format!("Cleared NVMe cache for '{id}'"),
        &bucket,
        true,
        format!("Evicted {cleared} cached object(s) from local NVMe"),
    );
    Ok(Json(serde_json::json!({ "ok": true, "cleared": cleared })))
}

pub(crate) async fn http_reset_offload_spend(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.router.ledger().reset_route(&id);
    svc.tasks.record_instant(
        "offload.spend",
        format!("Reset spend ledger for '{id}'"),
        &id,
        true,
        "Monthly spend and egress counters reset to 0",
    );
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}
