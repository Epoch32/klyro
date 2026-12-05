pub mod circuit;
pub mod router;

pub use circuit::{BackendHealthSnapshot, HealthTracker};
pub use router::{
    BudgetState, OffloadRouter, PolicyPluginEvaluator, RouteAction, RouteDecision, RouteRequest,
    RouterError,
};

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::manifest::{
        BudgetExceededAction, MediaOffload, OffloadRoute, PricingSpec, Provider, RoutingMode,
        RoutingPolicy, S3Offload, S3Provider, ServerlessProvider,
    };
    use nexus_core::policy_expr::TelemetrySnapshot;
    use nexus_core::types::{DriverUri, Hostname, ProviderRef, VaultUri};
    use nexus_telemetry::{SpendLedger, TelemetryHandle};
    use std::collections::BTreeMap;
    use std::time::Duration;

    fn sample_providers() -> BTreeMap<String, Provider> {
        let mut providers = BTreeMap::new();
        providers.insert(
            "cheap_s3".into(),
            Provider::S3(S3Provider {
                endpoint: "https://r2.example.com".into(),
                region: "auto".into(),
                credentials: VaultUri::parse("vault://providers/r2").unwrap(),
                force_path_style: false,
                pricing: Some(PricingSpec {
                    egress_per_gb_usd: Some(0.0),
                    class_a_per_million_usd: Some(4.5),
                    ..Default::default()
                }),
            }),
        );
        providers.insert(
            "gpu_cloud".into(),
            Provider::Serverless(ServerlessProvider {
                driver: DriverUri::parse("wasm://drivers/gpu.wasm").unwrap(),
                endpoint: None,
                credentials: VaultUri::parse("vault://providers/gpu").unwrap(),
                timeout: None,
                cold_start_ms: 200,
                allowed_domains: vec!["api.gpu.example".into()],
                pricing: Some(PricingSpec {
                    compute_per_hour_usd: Some(3.60),
                    egress_per_gb_usd: Some(0.10),
                    ..Default::default()
                }),
                config: BTreeMap::new(),
            }),
        );
        providers
    }

    #[test]
    fn spillover_and_hard_budget_cap_fallback() {
        let telem = TelemetryHandle::new(TelemetrySnapshot {
            local_gpu_util: 40.0,
            local_gpu_sessions: 1.0,
            ..Default::default()
        });
        let ledger = SpendLedger::new();
        let router = OffloadRouter::new(telem.clone(), ledger.clone(), HealthTracker::default());

        let mut offloads = BTreeMap::new();
        offloads.insert(
            "video".into(),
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
                    secondary: Some(ProviderRef::parse("provider.gpu_cloud").unwrap()),
                    backends: None,
                    hot_backend: None,
                    cold_backend: None,
                    spillover_when: Some("local.gpu.util > 80% || local.gpu.sessions >= 3".into()),
                    policy_plugin: None,
                    monthly_budget_usd: Some(10.0),
                    max_egress_gb_month: Some(100.0),
                    on_budget_exceeded: BudgetExceededAction::FallbackLocal,
                },
            }),
        );
        router.reload(sample_providers(), offloads).unwrap();

        let mut req = RouteRequest::simple("video", "media", "transcode");
        req.estimated_compute_secs = 600.0; // $0.60 at $3.60/hr

        // Local GPU idle -> stay local
        let d1 = router.route(&req).unwrap();
        assert_eq!(d1.action, RouteAction::ExecuteLocal);

        // Spike GPU > 80% -> spill over to cloud
        telem.set_snapshot(TelemetrySnapshot {
            local_gpu_util: 92.0,
            local_gpu_sessions: 2.0,
            ..Default::default()
        });
        let d2 = router.route(&req).unwrap();
        assert_eq!(d2.action, RouteAction::RouteBackend("provider.gpu_cloud".into()));
        assert!((d2.estimated_cost_usd - 0.60).abs() < 1e-6);

        // Spend $9.80 already -> next $0.60 request exceeds $10 cap -> forced local fallback
        ledger.record("video", 9.80, 0, 0.0);
        let d3 = router.route(&req).unwrap();
        assert_eq!(d3.action, RouteAction::ExecuteLocal);
        assert!(d3.budget_alert);
    }

    #[test]
    fn failover_respects_circuit_breaker() {
        let health = HealthTracker::new(2, Duration::from_secs(60));
        let router = OffloadRouter::new(
            TelemetryHandle::new(TelemetrySnapshot::default()),
            SpendLedger::new(),
            health.clone(),
        );

        let mut offloads = BTreeMap::new();
        offloads.insert(
            "objs".into(),
            OffloadRoute::S3(S3Offload {
                listen_host: Hostname::parse("s3.offload.nexus").unwrap(),
                bucket: "media".into(),
                key_prefix: None,
                client_encryption: true,
                cache: None,
                policy: RoutingPolicy {
                    mode: RoutingMode::Failover,
                    primary: None,
                    secondary: None,
                    backends: Some(vec![
                        ProviderRef::parse("provider.gpu_cloud").unwrap(),
                        ProviderRef::parse("provider.cheap_s3").unwrap(),
                    ]),
                    hot_backend: None,
                    cold_backend: None,
                    spillover_when: None,
                    policy_plugin: None,
                    monthly_budget_usd: Some(50.0),
                    max_egress_gb_month: None,
                    on_budget_exceeded: BudgetExceededAction::Reject,
                },
            }),
        );
        router.reload(sample_providers(), offloads).unwrap();

        let req = RouteRequest::simple("objs", "s3", "get");
        assert_eq!(
            router.route(&req).unwrap().action,
            RouteAction::RouteBackend("provider.gpu_cloud".into())
        );

        // Trip circuit breaker after 2 failures
        health.record_failure("provider.gpu_cloud");
        health.record_failure("provider.gpu_cloud");
        assert_eq!(
            router.route(&req).unwrap().action,
            RouteAction::RouteBackend("provider.cheap_s3".into())
        );
    }
}
