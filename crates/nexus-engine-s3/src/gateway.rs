use crate::S3Error;
use crate::auth::verify_incoming_sigv4;
use crate::cache::DiskLruCache;
use crate::sigv4::S3Credentials;
use crate::upstream::{ObjectBackend, StoredObject};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use nexus_core::manifest::WriteMode;
use nexus_offload_router::{OffloadRouter, RouteAction, RouteRequest};
use nexus_vault::{SealedSecret, Vault};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use tracing::warn;

#[derive(Clone)]
pub struct BucketConfig {
    pub route_id: String,
    pub client_encryption: bool,
    pub write_mode: WriteMode,
    pub local_credentials: Option<S3Credentials>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BucketObjectEntry {
    pub key: String,
    pub size: u64,
    pub etag: String,
    pub in_cache: bool,
}

#[derive(Debug, Clone)]
pub struct GatewayObjectData {
    pub bytes: Vec<u8>,
    pub etag: String,
    pub content_type: String,
    pub cache_status: &'static str,
    pub backend: String,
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

    pub fn bucket(&self, name: &str) -> Option<BucketConfig> {
        self.buckets.read().expect("s3 buckets lock").get(name).cloned()
    }

    fn backend(&self, id: &str) -> Option<Arc<dyn ObjectBackend>> {
        self.backends.read().expect("s3 backends lock").get(id).cloned()
    }

    /// Put an object through the full NVMe cache + Vault encryption + policy router pipeline.
    pub async fn put_bucket_object(
        &self,
        bucket: &str,
        key: &str,
        content_type: String,
        body: Vec<u8>,
    ) -> Result<(String, String), (StatusCode, &'static str, String)> {
        let Some(bcfg) = self.bucket(bucket) else {
            return Err((StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured".into()));
        };
        let etag = sha256_etag(&body);
        let cache_key = format!("{bucket}/{key}");
        if let Err(e) = self
            .cache
            .put(&cache_key, &body, etag.clone(), content_type.clone())
        {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, "InternalError", e.to_string()));
        }

        let mut req = RouteRequest::simple(&bcfg.route_id, "s3", "put_object");
        req.content_length = Some(body.len() as u64);
        req.is_write_op = true;

        let decision = self
            .router
            .route(&req)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, "RoutingError", e.to_string()))?;

        let backend_header = match decision.action {
            RouteAction::ExecuteLocal => "local".to_string(),
            RouteAction::Throttle => {
                return Err((StatusCode::TOO_MANY_REQUESTS, "SlowDown", decision.reason));
            }
            RouteAction::Reject => {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "ServiceUnavailable",
                    decision.reason,
                ));
            }
            RouteAction::RouteBackend(target_id) => {
                if let Some(backend) = self.backend(&target_id) {
                    let aad = format!("s3/{bucket}/{key}");
                    let payload = encode_for_upstream(&self.vault, bcfg.client_encryption, &aad, &body)
                        .map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, "EncryptionError", e.to_string())
                        })?;
                    let obj = StoredObject {
                        bytes: payload,
                        content_type,
                        etag: etag.clone(),
                    };
                    let ledger = self.router.ledger().clone();
                    let health = self.router.health().clone();
                    let route_id = bcfg.route_id.clone();
                    let est_cost = decision.estimated_cost_usd;

                    match bcfg.write_mode {
                        WriteMode::WriteThrough => {
                            let t0 = std::time::Instant::now();
                            if let Err(e) = backend.put(bucket, key, obj).await {
                                health.record_failure(&target_id);
                                return Err((StatusCode::BAD_GATEWAY, "UpstreamError", e.to_string()));
                            }
                            health.record_success(&target_id, t0.elapsed().as_secs_f64() * 1000.0);
                            ledger.record(&route_id, est_cost, 0, 0.0);
                        }
                        WriteMode::WriteBack => {
                            let b = bucket.to_string();
                            let k = key.to_string();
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

        Ok((etag, backend_header))
    }

    /// Get an object from hot NVMe LRU cache or decrypt & cache from upstream cloud S3.
    pub async fn get_bucket_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<GatewayObjectData, (StatusCode, &'static str, String)> {
        let Some(bcfg) = self.bucket(bucket) else {
            return Err((StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured".into()));
        };
        let cache_key = format!("{bucket}/{key}");

        if let Ok(Some(hit)) = self.cache.get(&cache_key) {
            return Ok(GatewayObjectData {
                bytes: hit.bytes,
                etag: hit.etag,
                content_type: hit.content_type,
                cache_status: "HIT",
                backend: "local-cache".into(),
            });
        }

        let req = RouteRequest::simple(&bcfg.route_id, "s3", "get_object");
        let decision = self
            .router
            .route(&req)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, "RoutingError", e.to_string()))?;

        match decision.action {
            RouteAction::ExecuteLocal => Err((
                StatusCode::NOT_FOUND,
                "NoSuchKey",
                "object not in local cache".into(),
            )),
            RouteAction::Throttle => Err((StatusCode::TOO_MANY_REQUESTS, "SlowDown", decision.reason)),
            RouteAction::Reject => Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "ServiceUnavailable",
                decision.reason,
            )),
            RouteAction::RouteBackend(target_id) => {
                let Some(backend) = self.backend(&target_id) else {
                    return Err((
                        StatusCode::BAD_GATEWAY,
                        "NoSuchBackend",
                        "upstream backend unavailable".into(),
                    ));
                };
                let t0 = std::time::Instant::now();
                match backend.get(bucket, key).await {
                    Ok(Some(obj)) => {
                        self.router
                            .health()
                            .record_success(&target_id, t0.elapsed().as_secs_f64() * 1000.0);
                        let aad = format!("s3/{bucket}/{key}");
                        let plaintext =
                            decode_from_upstream(&self.vault, bcfg.client_encryption, &aad, &obj.bytes)
                                .map_err(|e| {
                                    (StatusCode::INTERNAL_SERVER_ERROR, "DecryptionError", e.to_string())
                                })?;
                        self.router.ledger().record(
                            &bcfg.route_id,
                            decision.estimated_cost_usd,
                            obj.bytes.len() as u64,
                            0.0,
                        );
                        let _ = self.cache.put(
                            &cache_key,
                            &plaintext,
                            obj.etag.clone(),
                            obj.content_type.clone(),
                        );
                        Ok(GatewayObjectData {
                            bytes: plaintext,
                            etag: obj.etag,
                            content_type: obj.content_type,
                            cache_status: "MISS",
                            backend: target_id,
                        })
                    }
                    Ok(None) => Err((StatusCode::NOT_FOUND, "NoSuchKey", "object not found".into())),
                    Err(e) => {
                        self.router.health().record_failure(&target_id);
                        Err((StatusCode::BAD_GATEWAY, "UpstreamError", e.to_string()))
                    }
                }
            }
        }
    }

    pub async fn delete_bucket_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<(), (StatusCode, &'static str, String)> {
        let Some(bcfg) = self.bucket(bucket) else {
            return Err((StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured".into()));
        };
        self.cache.delete(&format!("{bucket}/{key}"));
        let req = RouteRequest::simple(&bcfg.route_id, "s3", "delete_object");
        if let Ok(decision) = self.router.route(&req) {
            if let RouteAction::RouteBackend(target_id) = decision.action {
                if let Some(backend) = self.backend(&target_id) {
                    let _ = backend.delete(bucket, key).await;
                }
            }
        }
        Ok(())
    }

    pub async fn list_bucket_entries(
        &self,
        bucket: &str,
        prefix: &str,
    ) -> Result<Vec<BucketObjectEntry>, (StatusCode, &'static str, String)> {
        let Some(bcfg) = self.bucket(bucket) else {
            return Err((StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured".into()));
        };

        let mut items: BTreeMap<String, BucketObjectEntry> = BTreeMap::new();
        let cache_prefix = format!("{bucket}/{prefix}");
        for (full_key, size, etag) in self.cache.list_prefix(&cache_prefix) {
            if let Some(k) = full_key.strip_prefix(&format!("{bucket}/")) {
                items.insert(
                    k.to_string(),
                    BucketObjectEntry {
                        key: k.to_string(),
                        size,
                        etag,
                        in_cache: true,
                    },
                );
            }
        }

        let req = RouteRequest::simple(&bcfg.route_id, "s3", "list_objects");
        if let Ok(decision) = self.router.route(&req) {
            if let RouteAction::RouteBackend(target_id) = decision.action {
                if let Some(backend) = self.backend(&target_id) {
                    if let Ok(remote) = backend.list(bucket, prefix).await {
                        for obj in remote {
                            items.entry(obj.key.clone()).or_insert(BucketObjectEntry {
                                key: obj.key,
                                size: obj.size,
                                etag: obj.etag,
                                in_cache: false,
                            });
                        }
                    }
                }
            }
        }

        Ok(items.into_values().collect())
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

fn check_bucket_auth(
    bcfg: &BucketConfig,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    payload: &[u8],
) -> Result<(), Response> {
    let Some(ref creds) = bcfg.local_credentials else {
        return Ok(());
    };
    verify_incoming_sigv4(
        method,
        uri.path(),
        uri.query().unwrap_or(""),
        headers,
        payload,
        creds,
    )
    .map_err(|code| s3_error_xml(StatusCode::FORBIDDEN, code, "S3 SigV4 authentication failed"))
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

async fn head_bucket(
    State(state): State<S3GatewayState>,
    Path(bucket): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "HEAD", &uri, &headers, &[]) {
        return resp;
    }
    StatusCode::OK.into_response()
}

async fn head_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "HEAD", &uri, &headers, &[]) {
        return resp;
    }
    match state.get_bucket_object(&bucket, &key).await {
        Ok(obj) => {
            let mut resp = StatusCode::OK.into_response();
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&obj.content_type) {
                h.insert(header::CONTENT_TYPE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.etag) {
                h.insert(header::ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.bytes.len().to_string()) {
                h.insert(header::CONTENT_LENGTH, v);
            }
            h.insert("x-nexus-cache", HeaderValue::from_static(obj.cache_status));
            resp
        }
        Err((status, _, _)) => status.into_response(),
    }
}

async fn put_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "PUT", &uri, &headers, &body) {
        return resp;
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    match state
        .put_bucket_object(&bucket, &key, content_type, body.to_vec())
        .await
    {
        Ok((etag, backend_header)) => {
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
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn get_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "GET", &uri, &headers, &[]) {
        return resp;
    }
    match state.get_bucket_object(&bucket, &key).await {
        Ok(obj) => {
            let mut resp = (StatusCode::OK, obj.bytes).into_response();
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&obj.content_type) {
                h.insert(header::CONTENT_TYPE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.etag) {
                h.insert(header::ETAG, v);
            }
            h.insert("x-nexus-cache", HeaderValue::from_static(obj.cache_status));
            if let Ok(v) = HeaderValue::from_str(&obj.backend) {
                h.insert("x-nexus-backend", v);
            }
            resp
        }
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn delete_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "DELETE", &uri, &headers, &[]) {
        return resp;
    }
    match state.delete_bucket_object(&bucket, &key).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn list_objects(
    State(state): State<S3GatewayState>,
    Path(bucket): Path<String>,
    Query(query): Query<ListQuery>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "GET", &uri, &headers, &[]) {
        return resp;
    }
    match state.list_bucket_entries(&bucket, &query.prefix).await {
        Ok(entries) => {
            let mut xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><Name>{bucket}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount>",
                query.prefix,
                entries.len()
            );
            for item in entries {
                xml.push_str(&format!(
                    "<Contents><Key>{}</Key><Size>{}</Size><ETag>{}</ETag></Contents>",
                    item.key, item.size, item.etag
                ));
            }
            xml.push_str("</ListBucketResult>");
            (StatusCode::OK, [(header::CONTENT_TYPE, "application/xml")], xml).into_response()
        }
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

pub fn build_s3_router(state: S3GatewayState) -> Router {
    Router::new()
        .route("/{bucket}", get(list_objects).head(head_bucket))
        .route(
            "/{bucket}/{*key}",
            get(get_object)
                .head(head_object)
                .put(put_object)
                .delete(delete_object),
        )
        .with_state(state)
}
