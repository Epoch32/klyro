use klyro_core::policy_expr::TelemetrySnapshot;
use std::fs;
use std::io::ErrorKind;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

static NVIDIA_SMI_MISSING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Default)]
struct PrevCounters {
    cpu_total: u64,
    cpu_idle: u64,
    net_rx_bytes: u64,
    net_tx_bytes: u64,
    sampled_at: Option<Instant>,
}

/// Samples Linux host CPU, RAM, disk, WAN throughput, and optional GPU utilization.
pub struct HostSampler {
    prev: PrevCounters,
    disk_path: String,
}

impl Default for HostSampler {
    fn default() -> Self {
        Self::new("/")
    }
}

impl HostSampler {
    pub fn new(disk_path: impl Into<String>) -> Self {
        Self {
            prev: PrevCounters::default(),
            disk_path: disk_path.into(),
        }
    }

    pub fn sample(&mut self) -> TelemetrySnapshot {
        let now = Instant::now();
        let elapsed_secs = self
            .prev
            .sampled_at
            .map(|t| now.duration_since(t).as_secs_f64().max(0.001))
            .unwrap_or(1.0);

        let local_cpu_util = self.sample_cpu_pct();
        let local_ram_util = sample_ram_pct();
        let local_disk_util = sample_disk_pct(&self.disk_path);
        let (local_wan_rx_mbps, local_wan_tx_mbps) = self.sample_net_mbps(elapsed_secs);
        let (local_gpu_util, local_gpu_vram, local_gpu_sessions) = sample_gpu();

        self.prev.sampled_at = Some(now);

        TelemetrySnapshot {
            local_cpu_util,
            local_ram_util,
            local_gpu_util,
            local_gpu_vram,
            local_gpu_sessions,
            local_disk_util,
            local_wan_tx_mbps,
            local_wan_rx_mbps,
            backend_rtt_ms: 0.0,
            budget_used_pct: 0.0,
        }
    }

    fn sample_cpu_pct(&mut self) -> f64 {
        let Ok(raw) = fs::read_to_string("/proc/stat") else {
            return 0.0;
        };
        let Some(first) = raw.lines().next() else {
            return 0.0;
        };
        let mut total = 0_u64;
        let mut idle = 0_u64;
        let mut count = 0_usize;
        for v in first
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse::<u64>().ok())
        {
            if count == 3 || count == 4 {
                idle = idle.saturating_add(v);
            }
            total = total.saturating_add(v);
            count += 1;
        }
        if count < 4 {
            return 0.0;
        }

        let pct = if self.prev.cpu_total > 0 && total > self.prev.cpu_total {
            let dt = (total - self.prev.cpu_total) as f64;
            let di = idle.saturating_sub(self.prev.cpu_idle) as f64;
            ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.prev.cpu_total = total;
        self.prev.cpu_idle = idle;
        pct
    }

    fn sample_net_mbps(&mut self, elapsed_secs: f64) -> (f64, f64) {
        let Ok(raw) = fs::read_to_string("/proc/net/dev") else {
            return (0.0, 0.0);
        };
        let mut rx = 0_u64;
        let mut tx = 0_u64;
        for line in raw.lines().skip(2) {
            let Some((iface, rest)) = line.split_once(':') else {
                continue;
            };
            if iface.trim() == "lo" {
                continue;
            }
            let mut nums = rest
                .split_whitespace()
                .filter_map(|v| v.parse::<u64>().ok());
            if let (Some(rx_val), Some(tx_val)) = (nums.next(), nums.nth(7)) {
                rx = rx.saturating_add(rx_val);
                tx = tx.saturating_add(tx_val);
            }
        }
        let (rx_mbps, tx_mbps) = if self.prev.sampled_at.is_some() {
            let drx = rx.saturating_sub(self.prev.net_rx_bytes) as f64;
            let dtx = tx.saturating_sub(self.prev.net_tx_bytes) as f64;
            (
                (drx * 8.0) / (elapsed_secs * 1_000_000.0),
                (dtx * 8.0) / (elapsed_secs * 1_000_000.0),
            )
        } else {
            (0.0, 0.0)
        };
        self.prev.net_rx_bytes = rx;
        self.prev.net_tx_bytes = tx;
        (rx_mbps, tx_mbps)
    }
}

fn sample_ram_pct() -> f64 {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return 0.0;
    };
    let mut total = 0_u64;
    let mut avail = 0_u64;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
    }
    if total == 0 {
        return 0.0;
    }
    ((total.saturating_sub(avail)) as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
}

fn sample_disk_pct(path: &str) -> f64 {
    let Ok(out) = Command::new("df").args(["-P", path]).output() else {
        return 0.0;
    };
    if !out.status.success() {
        return 0.0;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().nth(1) else {
        return 0.0;
    };
    line.split_whitespace()
        .nth(4)
        .and_then(|pct| pct.strip_suffix('%'))
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Probes local GPU utilization via NVIDIA `nvidia-smi` or AMD DRM sysfs (`gpu_busy_percent`).
fn sample_gpu() -> (f64, f64, f64) {
    if !NVIDIA_SMI_MISSING.load(Ordering::Relaxed) {
        match Command::new("nvidia-smi")
            .args([
                "--query-gpu=utilization.gpu,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
        {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(line) = text.lines().next() {
                    let mut parts = line.split(',').filter_map(|p| p.trim().parse::<f64>().ok());
                    if let (Some(util), Some(used), Some(total), None) =
                        (parts.next(), parts.next(), parts.next(), parts.next())
                    {
                        let vram_pct = if total > 0.0 {
                            (used / total * 100.0).clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        return (util, vram_pct, 0.0);
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                NVIDIA_SMI_MISSING.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    if let Ok(raw) = fs::read_to_string("/sys/class/drm/card0/device/gpu_busy_percent") {
        if let Ok(util) = raw.trim().parse::<f64>() {
            return (util, 0.0, 0.0);
        }
    }
    (0.0, 0.0, 0.0)
}

/// Shared handle holding the most recent host [`TelemetrySnapshot`] updated on a background tick.
#[derive(Clone)]
pub struct TelemetryHandle {
    latest: Arc<RwLock<TelemetrySnapshot>>,
}

impl TelemetryHandle {
    pub fn new(initial: TelemetrySnapshot) -> Self {
        Self {
            latest: Arc::new(RwLock::new(initial)),
        }
    }

    pub fn spawn(interval: Duration, disk_path: impl Into<String>) -> Self {
        let mut sampler = HostSampler::new(disk_path);
        let handle = Self::new(sampler.sample());
        let writer = handle.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Ok((next_sampler, snap)) = tokio::task::spawn_blocking(move || {
                    let snap = sampler.sample();
                    (sampler, snap)
                })
                .await
                else {
                    break;
                };
                sampler = next_sampler;
                *writer.latest.write().expect("telemetry lock") = snap;
            }
        });
        handle
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        self.latest.read().expect("telemetry lock").clone()
    }

    pub fn set_snapshot(&self, snap: TelemetrySnapshot) {
        *self.latest.write().expect("telemetry lock") = snap;
    }
}
