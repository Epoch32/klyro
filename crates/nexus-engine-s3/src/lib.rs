pub mod cache;
pub mod gateway;
pub mod upstream;

pub use cache::{CacheStats, CachedObject, DiskLruCache};
pub use gateway::{BucketConfig, S3GatewayState, build_s3_router};
pub use upstream::{MemoryObjectBackend, ObjectBackend, ObjectSummary, StoredObject};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum S3Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("vault error: {0}")]
    Vault(#[from] nexus_vault::VaultError),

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
    use nexus_core::manifest::{
        BudgetExceededAction, OffloadRoute, PricingSpec, Provider, RoutingMode, RoutingPolicy,
        S3Offload, S3Provider, WriteMode,
    };
    use nexus_core::policy_expr::TelemetrySnapshot;
    use nexus_core::types::{Hostname, ProviderRef, VaultUri};
    use nexus_offload_router::{HealthTracker, OffloadRouter};
    use nexus_telemetry::{SpendLedger, TelemetryHandle};
    use nexus_vault::{MasterKey, Vault};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn s3_gateway_caches_encrypts_tiers_and_enforces_budget() {
        let cache_dir = std::env::temp_dir().join("nexus_s3_gateway_test");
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
                listen_host: Hostname::parse("s3.offload.nexus").unwrap(),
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
            },
        );

        let app = build_s3_router(S3GatewayState {
            router,
            vault,
            cache: cache.clone(),
            buckets: Arc::new(buckets),
            backends: Arc::new(backends),
        });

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
        assert_eq!(resp.headers().get("x-nexus-backend").unwrap(), "provider.r2");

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
        assert_eq!(resp.headers().get("x-nexus-cache").unwrap(), "HIT");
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
        assert_eq!(resp.headers().get("x-nexus-cache").unwrap(), "MISS");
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
        assert_eq!(resp.headers().get("x-nexus-backend").unwrap(), "local");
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
}
