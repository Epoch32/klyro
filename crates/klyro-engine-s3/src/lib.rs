pub mod auth;
pub mod cache;
pub mod gateway;
mod http_handlers;
pub mod sigv4;
pub mod upstream;
mod xml;

pub use auth::verify_incoming_sigv4;
pub use cache::{CacheStats, CachedObject, DiskLruCache};
pub use gateway::{BucketConfig, BucketObjectEntry, GatewayObjectData, S3GatewayState};
pub use http_handlers::build_s3_router;
pub use sigv4::{
    HttpS3Backend, S3Credentials, S3ProbeResult, SigV4Request, hmac_sha256, sign_s3_request,
};
pub use upstream::{MemoryObjectBackend, ObjectBackend, ObjectSummary, StoredObject};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum S3Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("vault error: {0}")]
    Vault(#[from] klyro_vault::VaultError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("upstream error: {0}")]
    Upstream(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use klyro_core::manifest::{
        BudgetExceededAction, OffloadRoute, PricingSpec, Provider, RoutingMode, RoutingPolicy,
        S3Offload, S3Provider, WriteMode,
    };
    use klyro_core::policy_expr::TelemetrySnapshot;
    use klyro_core::types::{Hostname, ProviderRef, VaultUri};
    use klyro_offload_router::{HealthTracker, OffloadRouter};
    use klyro_telemetry::{SpendLedger, TelemetryHandle};
    use klyro_vault::{MasterKey, Vault};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn s3_gateway_caches_encrypts_tiers_and_enforces_budget() {
        let cache_dir = std::env::temp_dir().join("klyro_s3_gateway_test");
        let _ = std::fs::remove_dir_all(&cache_dir);

        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let cache = DiskLruCache::new(cache_dir.clone(), 1024 * 1024).unwrap();
        let ledger = SpendLedger::new();
        let router = OffloadRouter::new(
            TelemetryHandle::new(TelemetrySnapshot::default()),
            ledger.clone(),
            HealthTracker::default(),
        );

        let mut providers = BTreeMap::new();
        providers.insert(
            "r2".into(),
            Provider::S3(S3Provider {
                endpoint: "https://r2.example.com".into(),
                region: "auto".into(),
                credentials: VaultUri::parse("vault://providers/r2").unwrap(),
                force_path_style: false,
                pricing: Some(PricingSpec {
                    class_a_per_million_usd: Some(4.5),
                    ..Default::default()
                }),
            }),
        );
        let mut offloads = BTreeMap::new();
        offloads.insert(
            "private_bucket".into(),
            OffloadRoute::S3(S3Offload {
                listen_host: Hostname::parse("s3.offload.klyro").unwrap(),
                bucket: "vault-data".into(),
                key_prefix: None,
                client_encryption: true,
                cache: None,
                policy: RoutingPolicy {
                    mode: RoutingMode::Tier,
                    primary: None,
                    secondary: None,
                    backends: None,
                    hot_backend: Some(ProviderRef::parse("local").unwrap()),
                    cold_backend: Some(ProviderRef::parse("provider.r2").unwrap()),
                    spillover_when: None,
                    policy_plugin: None,
                    monthly_budget_usd: Some(5.0),
                    max_egress_gb_month: None,
                    on_budget_exceeded: BudgetExceededAction::FallbackLocal,
                },
            }),
        );
        router.reload(providers, offloads).unwrap();

        let mem_upstream = Arc::new(MemoryObjectBackend::default());
        let mut backends: BTreeMap<String, Arc<dyn ObjectBackend>> = BTreeMap::new();
        backends.insert("provider.r2".into(), mem_upstream.clone());

        let mut buckets = BTreeMap::new();
        buckets.insert(
            "vault-data".into(),
            BucketConfig {
                route_id: "private_bucket".into(),
                client_encryption: true,
                write_mode: WriteMode::WriteThrough,
                local_credentials: None,
            },
        );

        let app = build_s3_router(S3GatewayState::new(
            router,
            vault,
            cache.clone(),
            buckets,
            backends,
        ));

        // 1. PUT object -> stored in local cache + encrypted in cloud upstream
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/vault-data/docs/secret.txt")
                    .body(Body::from("top-secret-payload"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("x-klyro-backend").unwrap(), "provider.r2");

        // Verify upstream cloud only ever saw encrypted ciphertext!
        let raw_cloud = mem_upstream
            .raw_object("vault-data", "docs/secret.txt")
            .unwrap();
        assert!(!raw_cloud.bytes.windows(10).any(|w| w == b"top-secret"));

        // 2. Hot GET -> served straight from local cache (HIT)
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/vault-data/docs/secret.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("x-klyro-cache").unwrap(), "HIT");
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        assert_eq!(&body[..], b"top-secret-payload");

        // 3. Evict from local cache -> cold GET pulls from cloud, decrypts, re-caches (MISS)
        cache.delete("vault-data/docs/secret.txt");
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/vault-data/docs/secret.txt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("x-klyro-cache").unwrap(), "MISS");
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        assert_eq!(&body[..], b"top-secret-payload");

        // 4. Exhaust $5.00 monthly budget -> next PUT falls back strictly to local!
        ledger.record("private_bucket", 5.0, 0, 0.0);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/vault-data/docs/local-only.txt")
                    .body(Body::from("stays-local"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("x-klyro-backend").unwrap(), "local");
        assert!(mem_upstream.raw_object("vault-data", "docs/local-only.txt").is_none());

        // 5. ListBucketResult XML returns both keys
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/vault-data?prefix=docs/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let xml = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), 8192)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(xml.contains("<Key>docs/secret.txt</Key>"));
        assert!(xml.contains("<Key>docs/local-only.txt</Key>"));

        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    #[tokio::test]
    async fn sigv4_http_s3_backend_signs_and_roundtrips_over_http() {
        // Verify deterministic AWS SigV4 signature calculation
        let creds = S3Credentials {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
        };
        let sig = sign_s3_request(
            &SigV4Request {
                method: "GET",
                host: "examplebucket.s3.amazonaws.com",
                canonical_uri: "/test.txt",
                canonical_query: "",
                payload: b"",
                region: "us-east-1",
                amz_date: "20130524T000000Z",
            },
            &creds,
        );
        assert!(sig.authorization.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request"
        ));
        assert_eq!(
            sig.content_sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        // Live HTTP roundtrip against a mock S3 server verifying SigV4 headers
        let store = Arc::new(MemoryObjectBackend::default());
        let app = {
            let s = store.clone();
            axum::Router::new()
                .route(
                    "/{bucket}/{*key}",
                    axum::routing::put({
                        let s = s.clone();
                        move |axum::extract::Path((b, k)): axum::extract::Path<(String, String)>,
                              headers: axum::http::HeaderMap,
                              body: axum::body::Bytes| async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("");
                            assert!(auth.starts_with("AWS4-HMAC-SHA256 "));
                            s.put(
                                &b,
                                &k,
                                StoredObject {
                                    bytes: body.to_vec(),
                                    content_type: "text/plain".into(),
                                    etag: "\"ok\"".into(),
                                },
                            )
                            .await
                            .unwrap();
                            StatusCode::OK
                        }
                    })
                    .get({
                        let s = s.clone();
                        move |axum::extract::Path((b, k)): axum::extract::Path<(String, String)>| async move {
                            match s.get(&b, &k).await.unwrap() {
                                Some(obj) => (StatusCode::OK, obj.bytes),
                                None => (StatusCode::NOT_FOUND, Vec::new()),
                            }
                        }
                    }),
                )
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = HttpS3Backend::new(format!("http://{addr}"), "auto", creds, true).unwrap();
        client
            .put(
                "media",
                "clip.txt",
                StoredObject {
                    bytes: b"hello-r2".to_vec(),
                    content_type: "text/plain".into(),
                    etag: "\"1\"".into(),
                },
            )
            .await
            .unwrap();
        let fetched = client.get("media", "clip.txt").await.unwrap().unwrap();
        assert_eq!(fetched.bytes, b"hello-r2");
    }
}
