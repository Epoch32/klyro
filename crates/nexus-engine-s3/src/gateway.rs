use crate::S3Error;
use crate::cache::DiskLruCache;
use crate::upstream::{ObjectBackend, StoredObject};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use nexus_core::manifest::WriteMode;
use nexus_offload_router::{OffloadRouter, RouteAction, RouteRequest};
use nexus_vault::{SealedSecret, Vault};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use tracing::warn;

#[derive(Clone)]
pub struct BucketConfig {
    pub route_id: String,
    pub client_encryption: bool,
    pub write_mode: WriteMode,
}

#[derive(Clone)]
pub struct S3GatewayState {
    pub router: OffloadRouter,
    pub vault: Arc<Vault>,
    pub cache: DiskLruCache,
    pub buckets: Arc<RwLock<BTreeMap<String, BucketConfig>>>,
    pub backends: Arc<RwLock<BTreeMap<String, Arc<dyn ObjectBackend>>>>,
}

impl S3GatewayState {
    pub fn new(
        router: OffloadRouter,
        vault: Arc<Vault>,
        cache: DiskLruCache,
        buckets: BTreeMap<String, BucketConfig>,
        backends: BTreeMap<String, Arc<dyn ObjectBackend>>,
    ) -> Self {
        Self {
            router,
            vault,
            cache,
            buckets: Arc::new(RwLock::new(buckets)),
            backends: Arc::new(RwLock::new(backends)),
        }
    }

    pub fn reload(
        &self,
        buckets: BTreeMap<String, BucketConfig>,
        backends: BTreeMap<String, Arc<dyn ObjectBackend>>,
    ) {
        *self.buckets.write().expect("s3 buckets lock") = buckets;
        *self.backends.write().expect("s3 backends lock") = backends;
    }

    fn bucket(&self, name: &str) -> Option<BucketConfig> {
        self.buckets.read().expect("s3 buckets lock").get(name).cloned()
    }

    fn backend(&self, id: &str) -> Option<Arc<dyn ObjectBackend>> {
        self.backends.read().expect("s3 backends lock").get(id).cloned()
    }
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default)]
    prefix: String,
}

fn sha256_etag(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{}\"", &hex[..32])
}

fn s3_error_xml(status: StatusCode, code: &str, message: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code><Message>{message}</Message></Error>"
    );
    (status, [(header::CONTENT_TYPE, "application/xml")], body).into_response()
}

fn encode_for_upstream(
    vault: &Vault,
    encrypt: bool,
    aad: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, S3Error> {
    if !encrypt {
        return Ok(plaintext.to_vec());
    }
    let sealed = vault.seal(aad, plaintext)?;
    Ok(serde_json::to_vec(&sealed)?)
}

fn decode_from_upstream(
    vault: &Vault,
    encrypt: bool,
    aad: &str,
    raw: &[u8],
) -> Result<Vec<u8>, S3Error> {
    if !encrypt {
        return Ok(raw.to_vec());
    }
    let sealed: SealedSecret = serde_json::from_slice(raw)?;
    Ok(vault.unseal(aad, &sealed)?)
}

async fn put_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    let etag = sha256_etag(&body);
    let cache_key = format!("{bucket}/{key}");
    if let Err(e) = state
        .cache
        .put(&cache_key, &body, etag.clone(), content_type.clone())
    {
        return s3_error_xml(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", &e.to_string());
    }

    let mut req = RouteRequest::simple(&bcfg.route_id, "s3", "put_object");
    req.content_length = Some(body.len() as u64);
    req.is_write_op = true;

    let decision = match state.router.route(&req) {
        Ok(d) => d,
        Err(e) => return s3_error_xml(StatusCode::INTERNAL_SERVER_ERROR, "RoutingError", &e.to_string()),
    };

    let backend_header = match decision.action {
        RouteAction::ExecuteLocal => "local".to_string(),
        RouteAction::Throttle => {
            return s3_error_xml(StatusCode::TOO_MANY_REQUESTS, "SlowDown", &decision.reason);
        }
        RouteAction::Reject => {
            return s3_error_xml(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", &decision.reason);
        }
        RouteAction::RouteBackend(target_id) => {
            if let Some(backend) = state.backend(&target_id) {
                let aad = format!("s3/{bucket}/{key}");
                let payload = match encode_for_upstream(&state.vault, bcfg.client_encryption, &aad, &body) {
                    Ok(p) => p,
                    Err(e) => {
                        return s3_error_xml(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "EncryptionError",
                            &e.to_string(),
                        );
                    }
                };
                let obj = StoredObject {
                    bytes: payload,
                    content_type,
                    etag: etag.clone(),
                };
                let ledger = state.router.ledger().clone();
                let health = state.router.health().clone();
                let route_id = bcfg.route_id.clone();
                let est_cost = decision.estimated_cost_usd;

                match bcfg.write_mode {
                    WriteMode::WriteThrough => {
                        let t0 = std::time::Instant::now();
                        if let Err(e) = backend.put(&bucket, &key, obj).await {
                            health.record_failure(&target_id);
                            return s3_error_xml(StatusCode::BAD_GATEWAY, "UpstreamError", &e.to_string());
                        }
                        health.record_success(&target_id, t0.elapsed().as_secs_f64() * 1000.0);
                        ledger.record(&route_id, est_cost, 0, 0.0);
                    }
                    WriteMode::WriteBack => {
                        let b = bucket.clone();
                        let k = key.clone();
                        let tid = target_id.clone();
                        tokio::spawn(async move {
                            let t0 = std::time::Instant::now();
                            match backend.put(&b, &k, obj).await {
                                Ok(()) => {
                                    health.record_success(&tid, t0.elapsed().as_secs_f64() * 1000.0);
                                    ledger.record(&route_id, est_cost, 0, 0.0);
                                }
                                Err(e) => {
                                    health.record_failure(&tid);
                                    warn!("async write_back upload to {tid} failed: {e}");
                                }
                            }
                        });
                    }
                }
            }
            target_id
        }
    };

    let mut resp = StatusCode::OK.into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&backend_header) {
        h.insert("x-nexus-backend", v);
    }
    resp
}

async fn get_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    let cache_key = format!("{bucket}/{key}");

    // 1. Hot NVMe LRU cache hit — zero cloud egress!
    if let Ok(Some(hit)) = state.cache.get(&cache_key) {
        return build_object_response(hit.bytes, &hit.etag, &hit.content_type, "HIT", "local-cache");
    }

    // 2. Cache miss — consult policy/budget router before fetching from cloud upstream.
    let req = RouteRequest::simple(&bcfg.route_id, "s3", "get_object");
    let decision = match state.router.route(&req) {
        Ok(d) => d,
        Err(e) => return s3_error_xml(StatusCode::INTERNAL_SERVER_ERROR, "RoutingError", &e.to_string()),
    };

    match decision.action {
        RouteAction::ExecuteLocal => {
            s3_error_xml(StatusCode::NOT_FOUND, "NoSuchKey", "object not in local cache")
        }
        RouteAction::Throttle => {
            s3_error_xml(StatusCode::TOO_MANY_REQUESTS, "SlowDown", &decision.reason)
        }
        RouteAction::Reject => {
            s3_error_xml(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", &decision.reason)
        }
        RouteAction::RouteBackend(target_id) => {
            let Some(backend) = state.backend(&target_id) else {
                return s3_error_xml(StatusCode::BAD_GATEWAY, "NoSuchBackend", "upstream backend unavailable");
            };
            let t0 = std::time::Instant::now();
            match backend.get(&bucket, &key).await {
                Ok(Some(obj)) => {
                    state
                        .router
                        .health()
                        .record_success(&target_id, t0.elapsed().as_secs_f64() * 1000.0);
                    let aad = format!("s3/{bucket}/{key}");
                    let plaintext =
                        match decode_from_upstream(&state.vault, bcfg.client_encryption, &aad, &obj.bytes) {
                            Ok(p) => p,
                            Err(e) => {
                                return s3_error_xml(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "DecryptionError",
                                    &e.to_string(),
                                );
                            }
                        };
                    state.router.ledger().record(
                        &bcfg.route_id,
                        decision.estimated_cost_usd,
                        obj.bytes.len() as u64,
                        0.0,
                    );
                    let _ = state.cache.put(
                        &cache_key,
                        &plaintext,
                        obj.etag.clone(),
                        obj.content_type.clone(),
                    );
                    build_object_response(plaintext, &obj.etag, &obj.content_type, "MISS", &target_id)
                }
                Ok(None) => s3_error_xml(StatusCode::NOT_FOUND, "NoSuchKey", "object not found"),
                Err(e) => {
                    state.router.health().record_failure(&target_id);
                    s3_error_xml(StatusCode::BAD_GATEWAY, "UpstreamError", &e.to_string())
                }
            }
        }
    }
}

fn build_object_response(
    bytes: Vec<u8>,
    etag: &str,
    content_type: &str,
    cache_status: &'static str,
    backend: &str,
) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(etag) {
        h.insert(header::ETAG, v);
    }
    h.insert("x-nexus-cache", HeaderValue::from_static(cache_status));
    if let Ok(v) = HeaderValue::from_str(backend) {
        h.insert("x-nexus-backend", v);
    }
    resp
}

async fn delete_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    state.cache.delete(&format!("{bucket}/{key}"));
    let req = RouteRequest::simple(&bcfg.route_id, "s3", "delete_object");
    if let Ok(decision) = state.router.route(&req) {
        if let RouteAction::RouteBackend(target_id) = decision.action {
            if let Some(backend) = state.backend(&target_id) {
                let _ = backend.delete(&bucket, &key).await;
            }
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn list_objects(
    State(state): State<S3GatewayState>,
    Path(bucket): Path<String>,
    Query(query): Query<ListQuery>,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };

    let mut items: BTreeMap<String, (u64, String)> = BTreeMap::new();
    let cache_prefix = format!("{bucket}/{}", query.prefix);
    for (full_key, size, etag) in state.cache.list_prefix(&cache_prefix) {
        if let Some(k) = full_key.strip_prefix(&format!("{bucket}/")) {
            items.insert(k.to_string(), (size, etag));
        }
    }

    let req = RouteRequest::simple(&bcfg.route_id, "s3", "list_objects");
    if let Ok(decision) = state.router.route(&req) {
        if let RouteAction::RouteBackend(target_id) = decision.action {
            if let Some(backend) = state.backend(&target_id) {
                if let Ok(remote) = backend.list(&bucket, &query.prefix).await {
                    for obj in remote {
                        items.entry(obj.key).or_insert((obj.size, obj.etag));
                    }
                }
            }
        }
    }

    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><Name>{bucket}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount>",
        query.prefix,
        items.len()
    );
    for (key, (size, etag)) in items {
        xml.push_str(&format!(
            "<Contents><Key>{key}</Key><Size>{size}</Size><ETag>{etag}</ETag></Contents>"
        ));
    }
    xml.push_str("</ListBucketResult>");
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/xml")], xml).into_response()
}

pub fn build_s3_router(state: S3GatewayState) -> Router {
    Router::new()
        .route("/{bucket}", get(list_objects))
        .route(
            "/{bucket}/{*key}",
            get(get_object).put(put_object).delete(delete_object),
        )
        .with_state(state)
}
