use super::sensors::{
    compute_power_summary, load_power_pricing, poll_smart_plug_watts, sample_rapl_watts,
    scan_hwmon_sensors,
};
use super::ups::{load_ups_config, probe_ups_status_cached};
use crate::system::host_manage::disk_ops::read_disk_io_stats;
use crate::system::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FINE_CAP: usize = 2_880; // 24h @ 30s resolution
const COARSE_CAP: usize = 1_440; // 30d @ 30m resolution
const COARSE_BUCKET_MS: u64 = 30 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricPoint {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub load_1m: f32,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
    pub disk_read_bps: f64,
    pub disk_write_bps: f64,
    pub temp_max_c: Option<f32>,
    pub watts: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedHistory {
    fine: VecDeque<MetricPoint>,
    coarse: VecDeque<MetricPoint>,
}

#[derive(Clone)]
pub struct MetricsHistoryManager {
    data_dir: PathBuf,
    inner: Arc<Mutex<PersistedHistory>>,
}

struct PrevProcCounters {
    cpu_idle: u64,
    cpu_total: u64,
    net_rx: u64,
    net_tx: u64,
    ts_ms: u64,
}

impl MetricsHistoryManager {
    pub fn new(data_dir: &Path) -> Self {
        let path = data_dir.join("metrics_history.json");
        let loaded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedHistory>(&raw).ok())
            .unwrap_or_default();
        Self {
            data_dir: data_dir.to_path_buf(),
            inner: Arc::new(Mutex::new(loaded)),
        }
    }

    pub fn push(&self, pt: MetricPoint) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.fine.len() >= FINE_CAP {
            st.fine.pop_front();
        }
        st.fine.push_back(pt.clone());

        // Roll up into 30-minute coarse ring buffer for 7d/30d views
        let should_push_coarse = st
            .coarse
            .back()
            .map(|last| pt.ts_ms.saturating_sub(last.ts_ms) >= COARSE_BUCKET_MS)
            .unwrap_or(true);
        if should_push_coarse {
            if st.coarse.len() >= COARSE_CAP {
                st.coarse.pop_front();
            }
            st.coarse.push_back(pt);
        }
    }

    pub fn flush(&self) {
        let snapshot = {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::to_vec(&*st).ok()
        };
        if let Some(bytes) = snapshot {
            let _ = klyro_core::util::write_atomic(&self.data_dir.join("metrics_history.json"), &bytes, None);
        }
    }

    pub fn query(&self, range: &str) -> Vec<MetricPoint> {
        let now = now_unix_ms();
        let (window_ms, use_coarse, max_points): (u64, bool, usize) = match range {
            "1h" => (3_600_000, false, 120),
            "6h" => (6 * 3_600_000, false, 180),
            "24h" => (24 * 3_600_000, false, 240),
            "7d" => (7 * 24 * 3_600_000, true, 240),
            "30d" => (30 * 24 * 3_600_000, true, 240),
            _ => (24 * 3_600_000, false, 240),
        };
        let cutoff = now.saturating_sub(window_ms);
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let src: Vec<MetricPoint> = if use_coarse && !st.coarse.is_empty() {
            st.coarse.iter().filter(|p| p.ts_ms >= cutoff).cloned().collect()
        } else {
            st.fine.iter().filter(|p| p.ts_ms >= cutoff).cloned().collect()
        };
        downsample_points(&src, max_points)
    }

    pub fn spawn_sampler(&self) {
        let mgr = self.clone();
        tokio::spawn(async move {
            let mut prev = read_proc_counters();
            let mut tick_count: u64 = 0;
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                let data_dir = mgr.data_dir.clone();
                let Ok((
                    next_prev,
                    cpu_pct,
                    mem_pct,
                    load_1m,
                    net_rx_bps,
                    net_tx_bps,
                    disk_read_bps,
                    disk_write_bps,
                    temp_max_c,
                    sensor_w,
                    pricing,
                    ups_cfg,
                )) = tokio::task::spawn_blocking(move || {
                    let curr = read_proc_counters();
                    let dt_s = ((curr.ts_ms.saturating_sub(prev.ts_ms)) as f64 / 1000.0).max(1.0);
                    let d_total = curr.cpu_total.saturating_sub(prev.cpu_total);
                    let d_idle = curr.cpu_idle.saturating_sub(prev.cpu_idle);
                    let cpu_pct = if d_total > 0 {
                        (((d_total.saturating_sub(d_idle)) as f64 / d_total as f64) * 100.0)
                            .clamp(0.0, 100.0) as f32
                    } else {
                        0.0
                    };
                    let net_rx_bps = curr.net_rx.saturating_sub(prev.net_rx) as f64 / dt_s;
                    let net_tx_bps = curr.net_tx.saturating_sub(prev.net_tx) as f64 / dt_s;

                    let mem_pct = read_mem_pct();
                    let load_1m = read_load_1m();
                    let disk_io = read_disk_io_stats();
                    let disk_read_bps: f64 = disk_io.disks.iter().map(|d| d.read_bytes_per_sec).sum();
                    let disk_write_bps: f64 =
                        disk_io.disks.iter().map(|d| d.write_bytes_per_sec).sum();

                    let sensors = scan_hwmon_sensors();
                    let temp_max_c = sensors
                        .iter()
                        .filter(|s| s.kind == "temp")
                        .map(|s| s.value as f32)
                        .reduce(f32::max);
                    let hwmon_watts: f64 = sensors
                        .iter()
                        .filter(|s| s.kind == "power")
                        .map(|s| s.value)
                        .sum();
                    let rapl_w = sample_rapl_watts().unwrap_or(0.0);
                    let sensor_w = hwmon_watts + rapl_w;

                    let pricing = load_power_pricing(&data_dir);
                    let ups_cfg = load_ups_config(&data_dir);
                    (
                        curr,
                        cpu_pct,
                        mem_pct,
                        load_1m,
                        net_rx_bps,
                        net_tx_bps,
                        disk_read_bps,
                        disk_write_bps,
                        temp_max_c,
                        sensor_w,
                        pricing,
                        ups_cfg,
                    )
                })
                .await
                else {
                    break;
                };
                prev = next_prev;

                let ups_w = if ups_cfg.enabled {
                    probe_ups_status_cached(&ups_cfg, Duration::from_secs(20))
                        .await
                        .realpower_watts
                } else {
                    None
                };
                let plug_w = if ups_w.is_none() && !pricing.smart_plug_url.is_empty() {
                    poll_smart_plug_watts(&pricing.smart_plug_url).await
                } else {
                    None
                };
                let power = compute_power_summary(&pricing, ups_w, plug_w, sensor_w);

                mgr.push(MetricPoint {
                    ts_ms: now_unix_ms(),
                    cpu_pct: (cpu_pct * 10.0).round() / 10.0,
                    mem_pct: (mem_pct * 10.0).round() / 10.0,
                    load_1m,
                    net_rx_bps,
                    net_tx_bps,
                    disk_read_bps,
                    disk_write_bps,
                    temp_max_c,
                    watts: power.current_watts as f32,
                });

                tick_count += 1;
                if tick_count >= 10 {
                    tick_count = 0;
                    let m = mgr.clone();
                    let _ = tokio::task::spawn_blocking(move || m.flush()).await;
                }
            }
        });
    }
}

pub fn downsample_points(points: &[MetricPoint], max_points: usize) -> Vec<MetricPoint> {
    if points.len() <= max_points || max_points == 0 {
        return points.to_vec();
    }
    let chunk_size = points.len().div_ceil(max_points);
    let mut out = Vec::with_capacity(max_points);
    for chunk in points.chunks(chunk_size) {
        let n = chunk.len() as f64;
        let last = &chunk[chunk.len() - 1];
        let temps: Vec<f32> = chunk.iter().filter_map(|p| p.temp_max_c).collect();
        out.push(MetricPoint {
            ts_ms: last.ts_ms,
            cpu_pct: (chunk.iter().map(|p| p.cpu_pct as f64).sum::<f64>() / n) as f32,
            mem_pct: (chunk.iter().map(|p| p.mem_pct as f64).sum::<f64>() / n) as f32,
            load_1m: (chunk.iter().map(|p| p.load_1m as f64).sum::<f64>() / n) as f32,
            net_rx_bps: chunk.iter().map(|p| p.net_rx_bps).sum::<f64>() / n,
            net_tx_bps: chunk.iter().map(|p| p.net_tx_bps).sum::<f64>() / n,
            disk_read_bps: chunk.iter().map(|p| p.disk_read_bps).sum::<f64>() / n,
            disk_write_bps: chunk.iter().map(|p| p.disk_write_bps).sum::<f64>() / n,
            temp_max_c: temps.into_iter().reduce(f32::max),
            watts: (chunk.iter().map(|p| p.watts as f64).sum::<f64>() / n) as f32,
        });
    }
    out
}

fn read_proc_counters() -> PrevProcCounters {
    let mut cpu_idle = 0u64;
    let mut cpu_total = 0u64;
    if let Ok(stat) = std::fs::read_to_string("/proc/stat")
        && let Some(first) = stat.lines().next()
    {
        let vals: Vec<u64> = first
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse::<u64>().ok())
            .collect();
        cpu_total = vals.iter().sum();
        cpu_idle = vals.get(3).copied().unwrap_or(0) + vals.get(4).copied().unwrap_or(0);
    }

    let mut net_rx = 0u64;
    let mut net_tx = 0u64;
    if let Ok(dev) = std::fs::read_to_string("/proc/net/dev") {
        for line in dev.lines().skip(2) {
            if let Some((iface, rest)) = line.split_once(':') {
                let name = iface.trim();
                if name == "lo" || name.starts_with("veth") || name.starts_with("tap") {
                    continue;
                }
                let cols: Vec<u64> = rest
                    .split_whitespace()
                    .filter_map(|v| v.parse::<u64>().ok())
                    .collect();
                if cols.len() >= 9 {
                    net_rx = net_rx.saturating_add(cols[0]);
                    net_tx = net_tx.saturating_add(cols[8]);
                }
            }
        }
    }

    PrevProcCounters {
        cpu_idle,
        cpu_total,
        net_rx,
        net_tx,
        ts_ms: now_unix_ms(),
    }
}

fn read_mem_pct() -> f32 {
    let Ok(raw) = std::fs::read_to_string("/proc/meminfo") else {
        return 0.0;
    };
    let mut total = 0f64;
    let mut avail = 0f64;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        }
    }
    if total > 0.0 {
        (((total - avail) / total) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        0.0
    }
}

fn read_load_1m() -> f32 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f32>().ok())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_stores_and_downsamples_history() {
        let dir = std::env::temp_dir().join(format!("klyro-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mgr = MetricsHistoryManager::new(&dir);
        let base = now_unix_ms().saturating_sub(600_000);
        for i in 0..20u64 {
            mgr.push(MetricPoint {
                ts_ms: base + i * 30_000,
                cpu_pct: (10 + i) as f32,
                mem_pct: 40.0,
                load_1m: 0.5,
                net_rx_bps: 1000.0,
                net_tx_bps: 500.0,
                disk_read_bps: 2048.0,
                disk_write_bps: 1024.0,
                temp_max_c: Some(55.0),
                watts: 42.0,
            });
        }
        let all = mgr.query("1h");
        assert_eq!(all.len(), 20);
        let ds = downsample_points(&all, 5);
        assert!(ds.len() <= 5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
