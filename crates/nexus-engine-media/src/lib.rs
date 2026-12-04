pub mod hls;
pub mod transcode;

pub use hls::{MediaOriginState, build_media_router};
pub use transcode::{ParsedFfmpegJob, TranscodeDecision, TranscodeDispatcher, parse_ffmpeg_args};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("routing error: {0}")]
    Router(#[from] nexus_offload_router::RouterError),

    #[error("provisioner error: {0}")]
    Provisioner(#[from] nexus_provisioner::ProvisionerError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use nexus_core::manifest::{
        BudgetExceededAction, MediaOffload, OffloadRoute, Provider, ProvisionerProvider,
        RoutingMode, RoutingPolicy,
    };
    use nexus_core::policy_expr::TelemetrySnapshot;
    use nexus_core::types::{DriverUri, ProviderRef, VaultUri};
    use nexus_engine_s3::MemoryObjectBackend;
    use nexus_offload_router::{HealthTracker, OffloadRouter};
    use nexus_provisioner::{
        BoxFuture, CloudProvisionerDriver, ProvisionerError, ProvisionerManager, SpawnSpec,
        SpawnedInstance,
    };
    use nexus_telemetry::{SpendLedger, TelemetryHandle};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tower::ServiceExt;

    struct StubGpuDriver;
    impl CloudProvisionerDriver for StubGpuDriver {
        fn spawn_worker(&self, _spec: SpawnSpec) -> BoxFuture<'_, Result<SpawnedInstance, ProvisionerError>> {
            Box::pin(async {
                Ok(SpawnedInstance {
                    instance_id: "runpod-l4-01".into(),
                    hourly_cost_usd: 0.44,
                })
            })
        }
        fn terminate_worker(&self, _id: &str) -> BoxFuture<'_, Result<(), ProvisionerError>> {
            Box::pin(async { Ok(()) })
        }
        fn health_check(&self, _id: &str) -> BoxFuture<'_, Result<bool, ProvisionerError>> {
            Box::pin(async { Ok(true) })
        }
    }

    #[tokio::test]
    async fn media_origin_spills_transcode_to_cloud_gpu_and_serves_hls_segments() {
        let telem = TelemetryHandle::new(TelemetrySnapshot {
            local_gpu_util: 95.0,
            local_gpu_sessions: 4.0,
            ..Default::default()
        });
        let ledger = SpendLedger::new();
        let router = OffloadRouter::new(telem, ledger.clone(), HealthTracker::default());

        let prov_cfg = ProvisionerProvider {
            driver: DriverUri::parse("wasm://drivers/runpod.wasm").unwrap(),
            credentials: VaultUri::parse("vault://providers/runpod").unwrap(),
            region: Some("US-TX-3".into()),
            min_nodes: 0,
            max_nodes: 2,
            idle_shutdown_seconds: 300,
            deadman_timeout_seconds: 600,
            worker_bootstrap: None,
            allowed_domains: vec!["api.runpod.io".into()],
            pricing: None,
            config: BTreeMap::new(),
        };

        let mut providers = BTreeMap::new();
        providers.insert("runpod_gpu".into(), Provider::Provisioner(prov_cfg.clone()));

        let mut offloads = BTreeMap::new();
        offloads.insert(
            "video_transcode".into(),
            OffloadRoute::Media(MediaOffload {
                listen_rtmp: None,
                listen_srt: None,
                listen_whip: None,
                listen_http: None,
                enable_ffmpeg_shim: true,
                hw_accel: Default::default(),
                segment_storage: None,
                policy: RoutingPolicy {
                    mode: RoutingMode::Spillover,
                    primary: Some(ProviderRef::parse("local.gpu0").unwrap()),
                    secondary: Some(ProviderRef::parse("provider.runpod_gpu").unwrap()),
                    backends: None,
                    hot_backend: None,
                    cold_backend: None,
                    spillover_when: Some("local.gpu.util > 80% || local.gpu.sessions >= 3".into()),
                    policy_plugin: None,
                    monthly_budget_usd: Some(25.0),
                    max_egress_gb_month: None,
                    on_budget_exceeded: BudgetExceededAction::FallbackLocal,
                },
            }),
        );
        router.reload(providers, offloads).unwrap();

        let provisioner = ProvisionerManager::new("quic://home:7443", ledger);
        provisioner.register_pool("runpod_gpu", prov_cfg, Arc::new(StubGpuDriver));

        let dispatcher = Arc::new(TranscodeDispatcher::new(
            router,
            Some(provisioner),
            "/usr/bin/ffmpeg",
        ));
        let cloud_s3 = Arc::new(MemoryObjectBackend::default());
        let state = MediaOriginState::new(dispatcher, Some(("media".into(), cloud_s3)));
        let app = build_media_router(state.clone());

        // 1. Transcode plan endpoint spills over to auto-provisioned RunPod L4 GPU!
        let plan_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/transcode/plan")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"route_id":"video_transcode","args":["-i","movie.mkv","-c:v","h264_nvenc","out.m3u8"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(plan_resp.status(), StatusCode::OK);
        let decision: TranscodeDecision = serde_json::from_slice(
            &axum::body::to_bytes(plan_resp.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            decision,
            TranscodeDecision::RemoteWorker {
                provider_id: "provider.runpod_gpu".into(),
                instance_id: Some("runpod-l4-01".into()),
                job_id: "tx-1".into(),
            }
        );

        // 2. Ingest HLS playlist -> serve local -> evict local -> fault seamlessly from cloud S3!
        let ingest = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/ingest/live1/index.m3u8")
                    .body(Body::from("#EXTM3U\n#EXT-X-VERSION:3\nseg0.ts\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ingest.status(), StatusCode::OK);

        let local_get = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/live/live1/index.m3u8")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(local_get.headers().get("x-nexus-media-source").unwrap(), "local");
        assert_eq!(
            local_get.headers().get("content-type").unwrap(),
            "application/vnd.apple.mpegurl"
        );

        state.evict_local("live1", "index.m3u8");
        let cloud_get = app
            .oneshot(
                Request::builder()
                    .uri("/live/live1/index.m3u8")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cloud_get.headers().get("x-nexus-media-source").unwrap(), "cloud");
    }
}
