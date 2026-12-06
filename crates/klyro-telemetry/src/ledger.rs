use klyro_core::manifest::PricingSpec;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteUsage {
    pub spend_usd: f64,
    pub egress_bytes: u64,
    pub requests: u64,
    pub compute_seconds: f64,
    #[serde(default)]
    pub stored_bytes: u64,
    #[serde(default)]
    pub storage_spend_usd: f64,
    #[serde(default)]
    pub last_storage_sample_ms: u64,
}

impl RouteUsage {
    pub fn egress_gb(&self) -> f64 {
        self.egress_bytes as f64 / 1_000_000_000.0
    }

    pub fn stored_gb(&self) -> f64 {
        self.stored_bytes as f64 / 1_000_000_000.0
    }
}

/// Returns built-in provider pricing defaults for common S3 endpoints so cost tracking works
/// accurately even when a provider manifest doesn't specify custom rates.
pub fn default_pricing_for_endpoint(endpoint: &str) -> PricingSpec {
    let ep = endpoint.to_ascii_lowercase();
    if ep.contains("r2.cloudflarestorage.com") {
        // Cloudflare R2: $0 egress, $4.50/M Class A, $0.36/M Class B, $0.015/GB-mo storage
        PricingSpec {
            egress_per_gb_usd: Some(0.0),
            storage_per_gb_month_usd: Some(0.015),
            class_a_per_million_usd: Some(4.50),
            class_b_per_million_usd: Some(0.36),
            ..Default::default()
        }
    } else if ep.contains("backblazeb2.com") {
        // Backblaze B2: $0.01/GB egress, $0.40/M Class B, $0.006/GB-mo storage
        PricingSpec {
            egress_per_gb_usd: Some(0.01),
            storage_per_gb_month_usd: Some(0.006),
            class_a_per_million_usd: Some(0.0),
            class_b_per_million_usd: Some(0.40),
            ..Default::default()
        }
    } else if ep.contains("amazonaws.com") {
        // AWS S3 Standard: $0.09/GB egress, $5.00/M Class A, $0.40/M Class B, $0.023/GB-mo storage
        PricingSpec {
            egress_per_gb_usd: Some(0.09),
            storage_per_gb_month_usd: Some(0.023),
            class_a_per_million_usd: Some(5.00),
            class_b_per_million_usd: Some(0.40),
            ..Default::default()
        }
    } else {
        // Self-hosted MinIO / local LAN S3
        PricingSpec {
            egress_per_gb_usd: Some(0.0),
            storage_per_gb_month_usd: Some(0.0),
            class_a_per_million_usd: Some(0.0),
            class_b_per_million_usd: Some(0.0),
            ..Default::default()
        }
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedLedger {
    month_key: String,
    routes: BTreeMap<String, RouteUsage>,
}

fn current_month_key() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil year-month from Unix epoch days (Howard Hinnant algorithm)
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}")
}

struct LedgerInner {
    month_key: String,
    routes: BTreeMap<String, RouteUsage>,
    persist_path: Option<PathBuf>,
}

impl LedgerInner {
    fn maybe_roll_month(&mut self) {
        let now_key = current_month_key();
        if self.month_key != now_key {
            self.month_key = now_key;
            self.routes.clear();
        }
    }

    fn flush(&self) {
        let Some(ref path) = self.persist_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = PersistedLedger {
            month_key: self.month_key.clone(),
            routes: self.routes.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                let _ = fs::rename(&tmp, path);
            }
        }
    }
}

/// Thread-safe rolling monthly spend & egress ledger per offload route,
/// optionally persisted to disk across daemon restarts.
#[derive(Clone)]
pub struct SpendLedger {
    inner: Arc<RwLock<LedgerInner>>,
}

impl Default for SpendLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl SpendLedger {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(LedgerInner {
                month_key: current_month_key(),
                routes: BTreeMap::new(),
                persist_path: None,
            })),
        }
    }

    pub fn open(path: PathBuf) -> Self {
        let now_key = current_month_key();
        let loaded = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedLedger>(&raw).ok())
            .filter(|p| p.month_key == now_key);

        let routes = loaded.map(|p| p.routes).unwrap_or_default();
        Self {
            inner: Arc::new(RwLock::new(LedgerInner {
                month_key: now_key,
                routes,
                persist_path: Some(path),
            })),
        }
    }

    pub fn month_key(&self) -> String {
        self.inner.read().expect("spend ledger lock").month_key.clone()
    }

    pub fn record(
        &self,
        route_id: &str,
        spend_usd: f64,
        egress_bytes: u64,
        compute_seconds: f64,
    ) -> RouteUsage {
        let mut guard = self.inner.write().expect("spend ledger lock");
        guard.maybe_roll_month();
        let entry = guard.routes.entry(route_id.to_string()).or_default();
        entry.spend_usd += spend_usd.max(0.0);
        entry.egress_bytes = entry.egress_bytes.saturating_add(egress_bytes);
        entry.requests = entry.requests.saturating_add(1);
        entry.compute_seconds += compute_seconds.max(0.0);
        let out = entry.clone();
        guard.flush();
        out
    }

    /// Records an observed upstream bucket byte total and accrues GB-month storage spend
    /// via trapezoidal integration since the previous sample.
    pub fn record_storage_sample(
        &self,
        route_id: &str,
        stored_bytes: u64,
        storage_per_gb_month_usd: f64,
        now_ms: u64,
    ) -> RouteUsage {
        let mut guard = self.inner.write().expect("spend ledger lock");
        guard.maybe_roll_month();
        let entry = guard.routes.entry(route_id.to_string()).or_default();
        if entry.last_storage_sample_ms > 0
            && now_ms > entry.last_storage_sample_ms
            && storage_per_gb_month_usd > 0.0
        {
            let elapsed_secs =
                ((now_ms - entry.last_storage_sample_ms) as f64 / 1000.0).min(31.0 * 86_400.0);
            let avg_bytes = (entry.stored_bytes as f64 + stored_bytes as f64) / 2.0;
            let gb_months = (avg_bytes / 1_000_000_000.0) * (elapsed_secs / (30.0 * 86_400.0));
            let delta_usd = (gb_months * storage_per_gb_month_usd).max(0.0);
            entry.storage_spend_usd += delta_usd;
            entry.spend_usd += delta_usd;
        }
        entry.stored_bytes = stored_bytes;
        entry.last_storage_sample_ms = now_ms;
        let out = entry.clone();
        guard.flush();
        out
    }

    pub fn usage(&self, route_id: &str) -> RouteUsage {
        let guard = self.inner.read().expect("spend ledger lock");
        if guard.month_key != current_month_key() {
            return RouteUsage::default();
        }
        guard.routes.get(route_id).cloned().unwrap_or_default()
    }

    pub fn reset_route(&self, route_id: &str) {
        let mut guard = self.inner.write().expect("spend ledger lock");
        guard.routes.remove(route_id);
        guard.flush();
    }

    pub fn snapshot_all(&self) -> BTreeMap<String, RouteUsage> {
        let guard = self.inner.read().expect("spend ledger lock");
        if guard.month_key != current_month_key() {
            return BTreeMap::new();
        }
        guard.routes.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_reloads_spend_ledger() {
        let dir = std::env::temp_dir().join(format!("klyro-ledger-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("spend-ledger.json");

        let ledger = SpendLedger::open(path.clone());
        ledger.record("media_archive", 1.25, 2_000_000_000, 12.0);
        assert_eq!(ledger.usage("media_archive").requests, 1);

        let reloaded = SpendLedger::open(path);
        let u = reloaded.usage("media_archive");
        assert!((u.spend_usd - 1.25).abs() < 1e-6);
        assert_eq!(u.egress_bytes, 2_000_000_000);
        assert_eq!(u.requests, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_provider_pricing_presets() {
        let r2 = default_pricing_for_endpoint("https://abc.r2.cloudflarestorage.com");
        assert_eq!(r2.egress_per_gb_usd, Some(0.0));
        let aws = default_pricing_for_endpoint("https://s3.us-east-1.amazonaws.com");
        assert_eq!(aws.egress_per_gb_usd, Some(0.09));
    }

    #[test]
    fn accrues_storage_gb_month_spend_across_samples() {
        let ledger = SpendLedger::new();
        let t0 = 1_700_000_000_000u64;
        let fifteen_days_ms = 15 * 86_400 * 1000;
        let hundred_gb = 100_000_000_000u64;

        // First sample establishes baseline without retroactive spend
        let u0 = ledger.record_storage_sample("r2_backups", hundred_gb, 0.015, t0);
        assert_eq!(u0.stored_bytes, hundred_gb);
        assert!((u0.storage_spend_usd - 0.0).abs() < 1e-9);

        // 15 days later at 100 GB and $0.015/GB-month => 100 * 0.5 * 0.015 = $0.75
        let u1 = ledger.record_storage_sample(
            "r2_backups",
            hundred_gb,
            0.015,
            t0 + fifteen_days_ms,
        );
        assert!((u1.storage_spend_usd - 0.75).abs() < 1e-6);
        assert!((u1.spend_usd - 0.75).abs() < 1e-6);
    }
}
