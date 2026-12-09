//! Background alert evaluator polling thermals, disk capacity, UPS transitions,
//! ZFS pool health, workload crashes, and cloud offload spend budgets every 60s.

use crate::service::ControlService;
use crate::system::alerts::AlertSeverity;
use crate::system::host::{binary_exists, probe_storage_pools};
use crate::system::observatory::sensors::scan_hwmon_sensors;
use crate::system::observatory::ups::{load_ups_config, probe_ups_status_cached};
use crate::workloads::WorkloadState;
use klyro_core::manifest::OffloadRoute;
use std::collections::HashSet;
use std::time::Duration;
use tokio::process::Command;

pub fn spawn_alert_evaluator(svc: ControlService) {
    tokio::spawn(async move {
        // Let services settle for 20s after daemon startup before first sweep.
        tokio::time::sleep(Duration::from_secs(20)).await;
        let mut prev_on_battery = false;
        let mut prev_running_workloads: HashSet<String> = HashSet::new();
        let mut interval = tokio::time::interval(Duration::from_secs(60));

        loop {
            interval.tick().await;
            let rules = svc.alerts.rules();
            if !rules.enabled {
                continue;
            }

            // 1. Hardware thermals + disk capacity (offloaded to blocking pool)
            let temp_warn = rules.temp_warn_c;
            let disk_warn = rules.disk_usage_warn_pct;
            if let Ok((sensors, pools)) = tokio::task::spawn_blocking(|| {
                (scan_hwmon_sensors(), probe_storage_pools())
            })
            .await
            {
                for s in sensors.into_iter().filter(|s| s.kind == "temp") {
                    let val = s.value as f32;
                    let crit_thresh = s
                        .crit
                        .map(|c| c as f32)
                        .unwrap_or(temp_warn + 10.0)
                        .max(temp_warn + 5.0);
                    if val >= crit_thresh {
                        svc.alerts
                            .emit(
                                "thermal",
                                &format!("thermal:{}:{}", s.chip, s.label),
                                AlertSeverity::Critical,
                                format!("Critical temperature on {} ({:.0}°C)", s.label, val),
                                format!(
                                    "Sensor {} / {} reached {:.1}°C (critical threshold {:.0}°C).",
                                    s.chip, s.label, val, crit_thresh
                                ),
                            )
                            .await;
                    } else if val >= temp_warn {
                        svc.alerts
                            .emit(
                                "thermal",
                                &format!("thermal:{}:{}", s.chip, s.label),
                                AlertSeverity::Warning,
                                format!("High temperature on {} ({:.0}°C)", s.label, val),
                                format!(
                                    "Sensor {} / {} is at {:.1}°C (warning threshold {:.0}°C).",
                                    s.chip, s.label, val, temp_warn
                                ),
                            )
                            .await;
                    }
                }

                for pool in pools {
                    if pool.used_pct >= disk_warn {
                        let sev = if pool.used_pct >= 97.0 {
                            AlertSeverity::Critical
                        } else {
                            AlertSeverity::Warning
                        };
                        svc.alerts
                            .emit(
                                "storage",
                                &format!("disk_full:{}", pool.mountpoint),
                                sev,
                                format!(
                                    "Filesystem {} is {:.1}% full",
                                    pool.mountpoint, pool.used_pct
                                ),
                                format!(
                                    "Mount {} ({}) has reached {:.1}% capacity (threshold {:.0}%).",
                                    pool.mountpoint, pool.fstype, pool.used_pct, disk_warn
                                ),
                            )
                            .await;
                    }
                }
            }

            // 2. UPS battery transition alerts
            if rules.ups_alerts {
                let ups_cfg = load_ups_config(&svc.data_dir);
                if ups_cfg.enabled {
                    let ups = probe_ups_status_cached(&ups_cfg, Duration::from_secs(25)).await;
                    let on_battery = ups.connected
                        && (ups.state == "on_battery" || ups.state == "low_battery");
                    if ups.connected && ups.state == "low_battery" {
                        svc.alerts
                            .emit(
                                "ups",
                                "ups:low_battery",
                                AlertSeverity::Critical,
                                "UPS battery critically low",
                                format!(
                                    "UPS '{}' reports low battery ({:?}% charge, {:?}s runtime remaining).",
                                    ups_cfg.ups_name, ups.battery_charge_pct, ups.runtime_secs
                                ),
                            )
                            .await;
                    } else if on_battery && !prev_on_battery {
                        svc.alerts
                            .emit(
                                "ups",
                                "ups:on_battery",
                                AlertSeverity::Critical,
                                "UPS switched to battery power",
                                format!(
                                    "Utility power lost on '{}'. Charge: {:?}%, est. runtime: {:?}s.",
                                    ups_cfg.ups_name, ups.battery_charge_pct, ups.runtime_secs
                                ),
                            )
                            .await;
                    } else if !on_battery && prev_on_battery && ups.connected {
                        svc.alerts
                            .emit(
                                "ups",
                                "ups:power_restored",
                                AlertSeverity::Info,
                                "Utility power restored",
                                format!(
                                    "UPS '{}' is back online (charge: {:?}%).",
                                    ups_cfg.ups_name, ups.battery_charge_pct
                                ),
                            )
                            .await;
                    }
                    prev_on_battery = on_battery;
                }
            }

            // 3. ZFS pool health alerts
            if rules.storage_health_alerts
                && binary_exists("zpool")
                && let Ok(out) = Command::new("zpool")
                    .args(["list", "-Hp", "-o", "name,health"])
                    .output()
                    .await
                && out.status.success()
            {
                let txt = String::from_utf8_lossy(&out.stdout);
                for line in txt.lines() {
                    let mut cols = line.split('\t');
                    if let (Some(pool_name), Some(health)) = (cols.next(), cols.next())
                        && !health.eq_ignore_ascii_case("ONLINE")
                    {
                        svc.alerts
                            .emit(
                                "storage",
                                &format!("zfs_health:{pool_name}"),
                                AlertSeverity::Critical,
                                format!("ZFS pool '{pool_name}' is {health}"),
                                format!(
                                    "ZFS pool '{pool_name}' reported health state '{health}'. Inspect vdevs immediately in Storage → ZFS."
                                ),
                            )
                            .await;
                    }
                }
            }

            // 4. Workload crash / error state alerts
            if rules.workload_crash_alerts {
                let st = svc.raft.state();
                let mut current_running = HashSet::new();
                for id in st.workloads.keys() {
                    let entry = svc.workloads.refresh_entry(id);
                    match entry.state {
                        WorkloadState::Running => {
                            current_running.insert(id.clone());
                        }
                        WorkloadState::Failed => {
                            let err_msg = entry
                                .last_error
                                .unwrap_or_else(|| "entered failed state".into());
                            svc.alerts
                                .emit(
                                    "workload",
                                    &format!("workload_error:{id}"),
                                    AlertSeverity::Warning,
                                    format!("Workload '{id}' failed"),
                                    format!("Workload '{id}' is in failed state: {err_msg}"),
                                )
                                .await;
                        }
                        WorkloadState::Stopped if prev_running_workloads.contains(id) => {
                            if let Some(err) = entry.last_error {
                                svc.alerts
                                    .emit(
                                        "workload",
                                        &format!("workload_crash:{id}"),
                                        AlertSeverity::Warning,
                                        format!("Workload '{id}' exited unexpectedly"),
                                        format!("Workload '{id}' stopped with error: {err}"),
                                    )
                                    .await;
                            }
                        }
                        _ => {}
                    }
                }
                prev_running_workloads = current_running;
            }

            // 5. Cloud offload monthly spend budget alerts
            if rules.budget_alerts {
                let st = svc.raft.state();
                let usage_map = svc.router.ledger().snapshot_all();
                for (route_id, route) in &st.offloads {
                    let budget = match route {
                        OffloadRoute::S3(r) => r.policy.monthly_budget_usd,
                        OffloadRoute::StorageBlock(r) => r.policy.monthly_budget_usd,
                        OffloadRoute::StorageFile(r) => r.policy.monthly_budget_usd,
                        OffloadRoute::Media(r) => r.policy.monthly_budget_usd,
                        OffloadRoute::HttpEdge(r) => {
                            r.policy.as_ref().and_then(|p| p.monthly_budget_usd)
                        }
                    };
                    if let Some(limit) = budget
                        && limit > 0.0
                        && let Some(u) = usage_map.get(route_id)
                    {
                        let pct = (u.spend_usd / limit) * 100.0;
                        if pct >= 100.0 {
                            svc.alerts
                                .emit(
                                    "budget",
                                    &format!("budget_exceeded:{route_id}"),
                                    AlertSeverity::Critical,
                                    format!("Offload route '{route_id}' exceeded monthly budget"),
                                    format!(
                                        "Spend is ${:.2} / ${:.2} ({:.0}%). Offload routing may throttle or fail back locally.",
                                        u.spend_usd, limit, pct
                                    ),
                                )
                                .await;
                        } else if pct >= 85.0 {
                            svc.alerts
                                .emit(
                                    "budget",
                                    &format!("budget_warn:{route_id}"),
                                    AlertSeverity::Warning,
                                    format!("Offload route '{route_id}' at {:.0}% of budget", pct),
                                    format!(
                                        "Monthly spend for '{route_id}' reached ${:.2} of ${:.2}.",
                                        u.spend_usd, limit
                                    ),
                                )
                                .await;
                        }
                    }
                }
            }
        }
    });
}
