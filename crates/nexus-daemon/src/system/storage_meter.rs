use crate::service::ControlService;
use crate::system::now_unix_ms;
use nexus_core::manifest::{OffloadRoute, Provider};
use nexus_telemetry::default_pricing_for_endpoint;
use std::time::Duration;
use tracing::debug;

/// Resolves the storage rate ($/GB-month) configured for an S3 offload route's cold provider.
pub fn storage_rate_for_route(svc: &ControlService, route_id: &str) -> f64 {
    let st = svc.raft.state();
    let Some(OffloadRoute::S3(s3)) = st.offloads.get(route_id) else {
        return 0.0;
    };
    let Some(cold) = s3.policy.cold_backend.as_ref() else {
        return 0.0;
    };
    let Some(prov_name) = cold.as_str().strip_prefix("provider.") else {
        return 0.0;
    };
    let Some(Provider::S3(prov)) = st.providers.get(prov_name) else {
        return 0.0;
    };
    prov.pricing
        .as_ref()
        .and_then(|p| p.storage_per_gb_month_usd)
        .or_else(|| default_pricing_for_endpoint(&prov.endpoint).storage_per_gb_month_usd)
        .unwrap_or(0.0)
}

/// Samples a single S3 offload route's total bucket byte usage and accrues GB-month spend.
pub async fn sample_route_storage(svc: &ControlService, route_id: &str) -> Option<u64> {
    let bucket = {
        let st = svc.raft.state();
        match st.offloads.get(route_id) {
            Some(OffloadRoute::S3(s3)) => s3.bucket.clone(),
            _ => return None,
        }
    };
    let rate = storage_rate_for_route(svc, route_id);
    let entries = svc.s3_state.list_bucket_entries(&bucket, "").await.ok()?;
    let total_bytes: u64 = entries.iter().map(|e| e.size).sum();
    svc.router
        .ledger()
        .record_storage_sample(route_id, total_bytes, rate, now_unix_ms());
    debug!(
        route_id,
        bucket = %bucket,
        total_bytes,
        rate_per_gb_month = rate,
        "sampled S3 offload storage volume"
    );
    Some(total_bytes)
}

/// Samples every configured S3 offload route once.
pub async fn sample_all_s3_routes(svc: &ControlService) {
    let route_ids: Vec<String> = {
        let st = svc.raft.state();
        st.offloads
            .iter()
            .filter(|(_, r)| matches!(r, OffloadRoute::S3(_)))
            .map(|(id, _)| id.clone())
            .collect()
    };
    if route_ids.is_empty() {
        return;
    }
    for id in route_ids {
        let _ = sample_route_storage(svc, &id).await;
    }
    svc.tasks.notify_state_changed("offloads");
}

/// Spawns an hourly background loop that meters upstream S3 storage volume into the SpendLedger.
pub fn spawn_storage_meter(svc: ControlService) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        sample_all_s3_routes(&svc).await;
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        tick.tick().await;
        loop {
            tick.tick().await;
            sample_all_s3_routes(&svc).await;
        }
    });
}
