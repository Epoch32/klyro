use crate::service::ControlService;
use klyro_observatory::alerts::AlertSeverity;
use klyro_observatory::ups::{UpsConfig, load_ups_config, probe_ups_status_cached};
use std::fs;
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

const UPSMON_CONF_PATH: &str = "/etc/nut/upsmon.conf";
const BEGIN_MARKER: &str = "# BEGIN KLYRO MANAGED";
const END_MARKER: &str = "# END KLYRO MANAGED";

/// Renders a POSIX shutdown hook script invoked by NUT `upsmon` (`SHUTDOWNCMD`).
pub fn render_ups_shutdown_script(cfg: &UpsConfig) -> String {
    let mut out = String::from("#!/bin/sh\n# Managed by Klyro UPS integration\n");
    if cfg.stop_workloads_first {
        out.push_str("if command -v klyroctl >/dev/null 2>&1; then\n");
        out.push_str("  timeout 45 klyroctl workload stop --all >/dev/null 2>&1 || true\n");
        out.push_str("fi\n");
    }
    if cfg.sync_filesystems {
        out.push_str("sync\n");
    }
    out.push_str("exec systemctl poweroff\n");
    out
}

/// Idempotently inserts, updates, or removes the Klyro-managed `SHUTDOWNCMD` block in `upsmon.conf`.
pub fn upsert_upsmon_managed_block(
    existing: &str,
    cfg: &UpsConfig,
    shutdown_script: &Path,
) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in existing.lines() {
        if line.trim() == BEGIN_MARKER {
            inside = true;
            continue;
        }
        if line.trim() == END_MARKER {
            inside = false;
            continue;
        }
        if !inside {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = kept.join("\n");
    if cfg.enabled && cfg.auto_shutdown_enabled {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!(
            "{BEGIN_MARKER}\n\
             # Active UPS target: {}\n\
             SHUTDOWNCMD \"{}\"\n\
             {END_MARKER}\n",
            cfg.ups_name,
            shutdown_script.display()
        ));
    } else if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Writes the shutdown hook script and updates `/etc/nut/upsmon.conf` when running as root with NUT installed.
pub async fn sync_nut_upsmon(data_dir: &Path, cfg: &UpsConfig) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    let is_root = unsafe { libc::geteuid() == 0 };
    #[cfg(not(target_os = "linux"))]
    let is_root = false;

    let conf_path = Path::new(UPSMON_CONF_PATH);
    if !is_root || !conf_path.is_file() {
        return Ok(false);
    }

    let script_path = data_dir.join("run").join("ups-shutdown.sh");
    if let Some(parent) = script_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir run dir: {e}"))?;
    }
    fs::write(&script_path, render_ups_shutdown_script(cfg))
        .map_err(|e| format!("write {}: {e}", script_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o750));
    }

    let existing = fs::read_to_string(conf_path)
        .map_err(|e| format!("read {UPSMON_CONF_PATH}: {e}"))?;
    let updated = upsert_upsmon_managed_block(&existing, cfg, &script_path);
    if updated != existing {
        let tmp = conf_path.with_extension("conf.tmp");
        fs::write(&tmp, &updated).map_err(|e| format!("write upsmon.conf.tmp: {e}"))?;
        fs::rename(&tmp, conf_path).map_err(|e| format!("rename upsmon.conf: {e}"))?;
        let active = Command::new("systemctl")
            .args(["is-active", "--quiet", "nut-monitor.service"])
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        if active {
            let _ = Command::new("systemctl")
                .args(["reload-or-restart", "nut-monitor.service"])
                .status()
                .await;
        }
    }
    Ok(true)
}

/// Optional background UPS shutdown guardian. Syncs NUT `upsmon` on startup and keeps polling
/// as a fallback for custom battery/runtime thresholds or hosts without `upsmon`.
pub fn spawn_ups_guardian(svc: ControlService) {
    tokio::spawn(async move {
        let initial_cfg = load_ups_config(&svc.data_dir);
        if initial_cfg.enabled
            && let Err(e) = sync_nut_upsmon(&svc.data_dir, &initial_cfg).await
        {
            warn!(error = %e, "initial NUT upsmon sync failed");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_shutdown_script_with_flags() {
        let cfg = UpsConfig {
            stop_workloads_first: true,
            sync_filesystems: true,
            ..Default::default()
        };
        let s = render_ups_shutdown_script(&cfg);
        assert!(s.contains("klyroctl workload stop --all"));
        assert!(s.contains("sync\n"));
        assert!(s.contains("exec systemctl poweroff"));

        let min_cfg = UpsConfig {
            stop_workloads_first: false,
            sync_filesystems: false,
            ..Default::default()
        };
        let m = render_ups_shutdown_script(&min_cfg);
        assert!(!m.contains("klyroctl"));
        assert!(!m.contains("sync\n"));
    }

    #[test]
    fn upserts_and_removes_upsmon_managed_block() {
        let base = "MONITOR ups@localhost 1 user pass master\n";
        let cfg = UpsConfig {
            enabled: true,
            auto_shutdown_enabled: true,
            ups_name: "apc@localhost".into(),
            ..Default::default()
        };
        let script = Path::new("/var/lib/klyro/run/ups-shutdown.sh");
        let with_block = upsert_upsmon_managed_block(base, &cfg, script);
        assert!(with_block.contains("MONITOR ups@localhost 1 user pass master"));
        assert!(with_block.contains("SHUTDOWNCMD \"/var/lib/klyro/run/ups-shutdown.sh\""));
        assert!(with_block.contains("apc@localhost"));

        // Updating replaces in place (no duplicate blocks)
        let updated = upsert_upsmon_managed_block(&with_block, &cfg, script);
        assert_eq!(updated.matches(BEGIN_MARKER).count(), 1);

        // Disabling removes the managed block while preserving user config
        let disabled = UpsConfig {
            enabled: false,
            auto_shutdown_enabled: false,
            ..cfg
        };
        let removed = upsert_upsmon_managed_block(&updated, &disabled, script);
        assert!(removed.contains("MONITOR ups@localhost 1 user pass master"));
        assert!(!removed.contains(BEGIN_MARKER));
    }
}
