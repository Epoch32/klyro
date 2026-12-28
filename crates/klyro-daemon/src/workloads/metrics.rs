use crate::system::now_unix_ms;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::sync::{Arc, RwLock};
use std::time::Instant;

const MAX_HISTORY_SAMPLES: usize = 30;

#[derive(Debug, Clone, Default, Serialize)]
pub struct WorkloadMetricSample {
    pub ts_ms: u64,
    pub cpu_pct: f32,
    pub rss_bytes: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkloadMetricsSnapshot {
    pub workload_id: String,
    pub running: bool,
    pub pid: u32,
    pub current: WorkloadMetricSample,
    pub history: Vec<WorkloadMetricSample>,
}

#[derive(Debug, Clone)]
struct MetricTracker {
    last_pid: u32,
    last_ticks: u64,
    last_cgroup_usec: Option<u64>,
    last_instant: Instant,
    history: VecDeque<WorkloadMetricSample>,
}

#[derive(Clone, Default)]
pub struct WorkloadMetricsStore {
    trackers: Arc<RwLock<BTreeMap<String, MetricTracker>>>,
}

impl WorkloadMetricsStore {
    pub fn latest(&self, id: &str) -> Option<WorkloadMetricSample> {
        self.trackers
            .read()
            .ok()?
            .get(id)
            .and_then(|t| t.history.back().cloned())
    }

    pub fn sample(
        &self,
        id: &str,
        pid: Option<u32>,
        net_ifaces: &[String],
    ) -> WorkloadMetricsSnapshot {
        let Some(pid) = pid.filter(|&p| p > 0) else {
            let history = self
                .trackers
                .read()
                .ok()
                .and_then(|m| m.get(id).map(|t| t.history.iter().cloned().collect()))
                .unwrap_or_default();
            return WorkloadMetricsSnapshot {
                workload_id: id.to_string(),
                running: false,
                pid: 0,
                current: WorkloadMetricSample {
                    ts_ms: now_unix_ms(),
                    ..Default::default()
                },
                history,
            };
        };

        let cg_sample = super::systemd::read_vm_cgroup_v2(id);
        let (total_ticks, total_rss, total_read, total_write) = if let Some(cg) = cg_sample {
            (0u64, cg.memory_current, cg.io_read_bytes, cg.io_write_bytes)
        } else {
            let pids = collect_process_tree(pid);
            let mut ticks: u64 = 0;
            let mut rss: u64 = 0;
            let mut read_b: u64 = 0;
            let mut write_b: u64 = 0;
            for p in &pids {
                if let Ok(raw) = fs::read_to_string(format!("/proc/{p}/stat"))
                    && let Some(t) = parse_proc_stat_ticks(&raw)
                {
                    ticks = ticks.saturating_add(t);
                }
                if let Ok(raw) = fs::read_to_string(format!("/proc/{p}/status"))
                    && let Some(r) = parse_proc_status_rss(&raw)
                {
                    rss = rss.saturating_add(r);
                }
                if let Ok(raw) = fs::read_to_string(format!("/proc/{p}/io")) {
                    let (r, w) = parse_proc_io(&raw);
                    read_b = read_b.saturating_add(r);
                    write_b = write_b.saturating_add(w);
                }
            }
            (ticks, rss, read_b, write_b)
        };

        let (net_rx_bytes, net_tx_bytes) = sum_net_iface_bytes(net_ifaces);
        let now = Instant::now();
        let clk_tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;

        let mut guard = self.trackers.write().expect("metrics lock");
        let tracker = guard.entry(id.to_string()).or_insert_with(|| MetricTracker {
            last_pid: pid,
            last_ticks: total_ticks,
            last_cgroup_usec: cg_sample.map(|c| c.cpu_usage_usec),
            last_instant: now,
            history: VecDeque::with_capacity(MAX_HISTORY_SAMPLES),
        });

        let cpu_pct = if tracker.last_pid == pid {
            let dt = now.duration_since(tracker.last_instant).as_secs_f64();
            if let (Some(cg), Some(prev_usec)) = (cg_sample, tracker.last_cgroup_usec) {
                if dt >= 0.05 && cg.cpu_usage_usec >= prev_usec {
                    let d_usec = (cg.cpu_usage_usec - prev_usec) as f64;
                    ((d_usec / 1_000_000.0) / dt * 100.0).clamp(0.0, 12800.0) as f32
                } else {
                    tracker.history.back().map(|s| s.cpu_pct).unwrap_or(0.0)
                }
            } else if dt >= 0.05 && total_ticks >= tracker.last_ticks {
                let d_ticks = (total_ticks - tracker.last_ticks) as f64;
                ((d_ticks / clk_tck) / dt * 100.0).clamp(0.0, 12800.0) as f32
            } else {
                tracker.history.back().map(|s| s.cpu_pct).unwrap_or(0.0)
            }
        } else {
            tracker.history.clear();
            0.0
        };

        tracker.last_pid = pid;
        tracker.last_ticks = total_ticks;
        tracker.last_cgroup_usec = cg_sample.map(|c| c.cpu_usage_usec);
        tracker.last_instant = now;

        let sample = WorkloadMetricSample {
            ts_ms: now_unix_ms(),
            cpu_pct: (cpu_pct * 10.0).round() / 10.0,
            rss_bytes: total_rss,
            disk_read_bytes: total_read,
            disk_write_bytes: total_write,
            net_rx_bytes,
            net_tx_bytes,
        };
        if tracker.history.len() >= MAX_HISTORY_SAMPLES {
            tracker.history.pop_front();
        }
        tracker.history.push_back(sample.clone());

        WorkloadMetricsSnapshot {
            workload_id: id.to_string(),
            running: true,
            pid,
            current: sample,
            history: tracker.history.iter().cloned().collect(),
        }
    }
}

/// Collects `root_pid` and up to 64 descendant PIDs via `/proc/<pid>/task/*/children`.
fn collect_process_tree(root_pid: u32) -> Vec<u32> {
    let mut out = vec![root_pid];
    let mut idx = 0usize;
    while idx < out.len() && out.len() < 64 {
        let pid = out[idx];
        idx += 1;
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for entry in tasks.flatten() {
            let children_path = entry.path().join("children");
            if let Ok(raw) = fs::read_to_string(children_path) {
                for tok in raw.split_whitespace() {
                    if let Ok(child) = tok.parse::<u32>()
                        && !out.contains(&child)
                        && out.len() < 64
                    {
                        out.push(child);
                    }
                }
            }
        }
    }
    out
}

/// Sums RX and TX bytes across the given host network interface names (e.g. TAPs).
fn sum_net_iface_bytes(ifaces: &[String]) -> (u64, u64) {
    let mut rx: u64 = 0;
    let mut tx: u64 = 0;
    for iface in ifaces {
        if iface.is_empty() {
            continue;
        }
        let base = format!("/sys/class/net/{iface}/statistics");
        if let Ok(s) = fs::read_to_string(format!("{base}/rx_bytes"))
            && let Ok(v) = s.trim().parse::<u64>()
        {
            rx = rx.saturating_add(v);
        }
        if let Ok(s) = fs::read_to_string(format!("{base}/tx_bytes"))
            && let Ok(v) = s.trim().parse::<u64>()
        {
            tx = tx.saturating_add(v);
        }
    }
    (rx, tx)
}

/// Parses `utime + stime` ticks from a `/proc/<pid>/stat` line (handling spaces inside comm).
pub fn parse_proc_stat_ticks(raw: &str) -> Option<u64> {
    let rparen = raw.rfind(')')?;
    let after = raw.get(rparen + 1..)?.trim();
    // After ')': field 3 is state (index 0), utime is field 14 (index 11), stime is field 15 (index 12).
    let fields: Vec<&str> = after.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime.saturating_add(stime))
}

/// Parses `VmRSS:` (in KiB) from `/proc/<pid>/status` and returns bytes.
pub fn parse_proc_status_rss(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kib.saturating_mul(1024));
        }
    }
    None
}

/// Parses `read_bytes:` and `write_bytes:` from `/proc/<pid>/io`.
pub fn parse_proc_io(raw: &str) -> (u64, u64) {
    let mut r = 0u64;
    let mut w = 0u64;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("read_bytes:")
            && let Ok(v) = rest.trim().parse::<u64>()
        {
            r = v;
        } else if let Some(rest) = line.strip_prefix("write_bytes:")
            && let Ok(v) = rest.trim().parse::<u64>()
        {
            w = v;
        }
    }
    (r, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_with_spaces_in_comm() {
        let stat = "1234 (cloud hypervisor) S 1 1234 1234 0 -1 4194304 10 0 0 0 150 45 0 0 20 0 4 0 100";
        assert_eq!(parse_proc_stat_ticks(stat), Some(195));
    }

    #[test]
    fn parses_proc_status_rss_and_io() {
        let status = "Name:\tqemu\nVmSize:\t2097152 kB\nVmRSS:\t524288 kB\nThreads:\t4\n";
        assert_eq!(parse_proc_status_rss(status), Some(524288 * 1024));

        let io = "rchar: 999\nwchar: 888\nread_bytes: 40960\nwrite_bytes: 81920\n";
        assert_eq!(parse_proc_io(io), (40960, 81920));
    }
}
