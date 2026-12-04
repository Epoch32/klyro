use nexus_core::manifest::PricingSpec;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteUsage {
    pub spend_usd: f64,
    pub egress_bytes: u64,
    pub requests: u64,
    pub compute_seconds: f64,
}

impl RouteUsage {
    pub fn egress_gb(&self) -> f64 {
        self.egress_bytes as f64 / 1_000_000_000.0
    }
}

/// Estimates incremental request cost from a provider's [`PricingSpec`].
pub fn estimate_cost(
    pricing: &PricingSpec,
    compute_seconds: f64,
    egress_bytes: u64,
    is_write_op: bool,
) -> f64 {
    let mut usd = 0.0;
    if let Some(per_sec) = pricing.compute_per_second_usd {
        usd += compute_seconds * per_sec;
    } else if let Some(per_hr) = pricing.compute_per_hour_usd {
        usd += (compute_seconds / 3600.0) * per_hr;
    }
    if let Some(per_gb) = pricing.egress_per_gb_usd {
        usd += (egress_bytes as f64 / 1_000_000_000.0) * per_gb;
    }
    if is_write_op {
        if let Some(per_m) = pricing.class_a_per_million_usd {
            usd += per_m / 1_000_000.0;
        }
    } else if let Some(per_m) = pricing.class_b_per_million_usd {
        usd += per_m / 1_000_000.0;
    }
    usd
}

/// Thread-safe rolling monthly spend & egress ledger per offload route.
#[derive(Clone, Default)]
pub struct SpendLedger {
    routes: Arc<RwLock<BTreeMap<String, RouteUsage>>>,
}

impl SpendLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &self,
        route_id: &str,
        spend_usd: f64,
        egress_bytes: u64,
        compute_seconds: f64,
    ) -> RouteUsage {
        let mut guard = self.routes.write().expect("spend ledger lock");
        let entry = guard.entry(route_id.to_string()).or_default();
        entry.spend_usd += spend_usd.max(0.0);
        entry.egress_bytes = entry.egress_bytes.saturating_add(egress_bytes);
        entry.requests = entry.requests.saturating_add(1);
        entry.compute_seconds += compute_seconds.max(0.0);
        entry.clone()
    }

    pub fn usage(&self, route_id: &str) -> RouteUsage {
        self.routes
            .read()
            .expect("spend ledger lock")
            .get(route_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn reset_route(&self, route_id: &str) {
        self.routes.write().expect("spend ledger lock").remove(route_id);
    }

    pub fn snapshot_all(&self) -> BTreeMap<String, RouteUsage> {
        self.routes.read().expect("spend ledger lock").clone()
    }
}
