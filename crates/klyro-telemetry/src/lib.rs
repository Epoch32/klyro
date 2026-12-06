pub mod ledger;
pub mod sampler;

pub use ledger::{RouteUsage, SpendLedger, default_pricing_for_endpoint, estimate_cost};
pub use sampler::{HostSampler, TelemetryHandle};

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_core::manifest::PricingSpec;

    #[test]
    fn host_sampler_reads_linux_metrics() {
        let mut sampler = HostSampler::default();
        let snap = sampler.sample();
        assert!((0.0..=100.0).contains(&snap.local_cpu_util));
        assert!((0.0..=100.0).contains(&snap.local_ram_util));
        assert!((0.0..=100.0).contains(&snap.local_disk_util));
    }

    #[test]
    fn spend_ledger_tracks_usage_and_estimates_cost() {
        let pricing = PricingSpec {
            compute_per_hour_usd: Some(0.36),
            egress_per_gb_usd: Some(0.09),
            class_a_per_million_usd: Some(4.50),
            ..Default::default()
        };
        let cost = estimate_cost(&pricing, 360.0, 1_000_000_000, true);
        assert!((cost - (0.036 + 0.09 + 0.000_004_5)).abs() < 1e-9);

        let ledger = SpendLedger::new();
        ledger.record("video_transcode", 1.25, 2_000_000_000, 120.0);
        ledger.record("video_transcode", 0.75, 500_000_000, 60.0);

        let usage = ledger.usage("video_transcode");
        assert!((usage.spend_usd - 2.0).abs() < 1e-9);
        assert!((usage.egress_gb() - 2.5).abs() < 1e-9);
        assert_eq!(usage.requests, 2);
    }
}
