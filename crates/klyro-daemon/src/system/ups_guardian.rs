use crate::service::ControlService;
use klyro_observatory::alerts::AlertSeverity;
use klyro_observatory::ups::{load_ups_config, probe_ups_status_cached};
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

/// Optional background UPS shutdown guardian. Sleeps completely idle if UPS is disabled.
pub fn spawn_ups_guardian(svc: ControlService) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        let mut consecutive_critical: u8 = 0;
        loop {
            interval.tick().await;
            let cfg = load_ups_config(&svc.data_dir);
            if !cfg.enabled || !cfg.auto_shutdown_enabled {
                consecutive_critical = 0;
                continue;
            }
            let snap = probe_ups_status_cached(&cfg, Duration::from_secs(20)).await;
            let on_batt =
                snap.connected && (snap.state == "on_battery" || snap.state == "low_battery");
            let low_charge = snap
                .battery_charge_pct
                .map(|c| c <= cfg.shutdown_battery_pct)
                .unwrap_or(false);
            let low_runtime = snap
                .runtime_secs
                .map(|r| r <= cfg.shutdown_runtime_secs)
                .unwrap_or(false);

            if on_batt && (snap.state == "low_battery" || low_charge || low_runtime) {
                consecutive_critical = consecutive_critical.saturating_add(1);
                warn!(
                    "UPS critical ({}/2): state={}, batt={:?}%, runtime={:?}s",
                    consecutive_critical, snap.state, snap.battery_charge_pct, snap.runtime_secs
                );
                if consecutive_critical >= 2 {
                    info!("UPS threshold reached — executing graceful Klyro host shutdown");
                    if svc.alerts.rules().ups_alerts {
                        svc.alerts
                            .emit(
                                "ups",
                                "ups:auto_shutdown",
                                AlertSeverity::Critical,
                                "UPS critical — shutting down host",
                                format!(
                                    "Battery charge {:?}% / runtime {:?}s reached shutdown threshold; stopping workloads and powering off.",
                                    snap.battery_charge_pct, snap.runtime_secs
                                ),
                            )
                            .await;
                    }
                    if cfg.stop_workloads_first {
                        let st = svc.raft.state();
                        for (id, wk) in &st.workloads {
                            let _ = svc.workloads.stop(id, wk, false).await;
                        }
                    }
                    if cfg.sync_filesystems {
                        let _ = Command::new("sync").output().await;
                    }
                    let _ = Command::new("systemctl").arg("poweroff").output().await;
                    break;
                }
            } else {
                consecutive_critical = 0;
            }
        }
    });
}
