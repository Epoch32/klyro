pub(crate) mod apt;
mod ctr;

pub use apt::run_apt_install_with_progress;
pub use ctr::run_ctr_pull_with_progress;

use super::{TaskHub, TaskProgress};
use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Maps a sub-operation's real `0.0..=100.0` progress into a slice `[start, end]`
/// of an overall task's percentage bar.
#[derive(Debug, Clone, Copy)]
pub struct ProgressWindow {
    pub start: u8,
    pub end: u8,
}

impl ProgressWindow {
    pub const fn full() -> Self {
        Self { start: 0, end: 100 }
    }

    pub const fn new(start: u8, end: u8) -> Self {
        Self { start, end }
    }

    pub fn map(self, sub_pct: f64) -> u8 {
        let clamped = sub_pct.clamp(0.0, 100.0);
        let span = f64::from(self.end.saturating_sub(self.start));
        let val = f64::from(self.start) + (span * clamped / 100.0);
        val.round().clamp(0.0, 100.0) as u8
    }
}

/// Rolling-window throughput estimator (2s window) for smooth speed & ETA readouts.
pub(super) struct SpeedTracker {
    samples: VecDeque<(Instant, u64)>,
}

impl SpeedTracker {
    pub(super) fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(16),
        }
    }

    pub(super) fn record(&mut self, now: Instant, bytes: u64) -> Option<u64> {
        self.samples.push_back((now, bytes));
        let cutoff = now.checked_sub(Duration::from_secs(2)).unwrap_or(now);
        while self.samples.len() > 2 && self.samples.front().is_some_and(|(t, _)| *t < cutoff) {
            self.samples.pop_front();
        }
        let (first_t, first_b) = self.samples.front().copied()?;
        let dt = now.saturating_duration_since(first_t).as_secs_f64();
        if dt < 0.15 || bytes <= first_b {
            return None;
        }
        Some(((bytes - first_b) as f64 / dt).round() as u64)
    }
}

/// Format bytes cleanly for human task summaries (e.g. "142.3 MiB").
pub fn fmt_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Extract the final non-redirect HTTP response's `Content-Length` from a `curl -D` header dump.
pub fn parse_content_length_from_headers(raw: &str) -> Option<u64> {
    let normalized = raw.replace("\r\n", "\n");
    let mut best: Option<u64> = None;
    for block in normalized.split("\n\n") {
        let mut lines = block.lines().filter(|l| !l.trim().is_empty());
        let Some(status_line) = lines.next() else {
            continue;
        };
        if !status_line.starts_with("HTTP/") {
            continue;
        }
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        // Ignore 3xx redirect headers — wait for the final 2xx payload header block.
        if (300..400).contains(&status_code) {
            continue;
        }
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    if let Ok(len) = v.trim().parse::<u64>() {
                        if len > 0 {
                            best = Some(len);
                        }
                    }
                }
            }
        }
    }
    best
}

/// Download a file over HTTP(S) using system `curl`, tracking real bytes written,
/// `Content-Length`, rolling transfer speed, and ETA at 4 Hz with zero extra Cargo deps.
pub async fn download_file_with_progress(
    tasks: &TaskHub,
    task_id: &str,
    url: &str,
    dest: &Path,
    stage: &str,
    window: ProgressWindow,
) -> Result<u64, String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("invalid destination path: {}", dest.display()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| format!("mkdir failed: {e}"))?;

    let fname = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let part = parent.join(format!("{fname}.part"));
    let headers_path = parent.join(format!("{fname}.headers"));
    let _ = tokio::fs::remove_file(&part).await;
    let _ = tokio::fs::remove_file(&headers_path).await;

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: if window.start > 0 {
                Some(window.start)
            } else {
                None
            },
            stage: Some(format!("Connecting — {stage}")),
            ..Default::default()
        },
        Some(format!("Connecting to download {stage}…")),
    );

    let mut child = Command::new("curl")
        .args(["-fSL", "--connect-timeout", "15", "-D"])
        .arg(&headers_path)
        .arg("-o")
        .arg(&part)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run curl: {e}"))?;

    let stderr_handle = child.stderr.take().map(|mut pipe| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).trim().to_string()
        })
    });

    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut speed_tracker = SpeedTracker::new();
    let mut known_total: Option<u64> = None;
    let mut last_bytes: u64 = 0;

    let status = loop {
        tokio::select! {
            wait_res = child.wait() => {
                break wait_res.map_err(|e| format!("curl wait error: {e}"))?;
            }
            _ = ticker.tick() => {
                if known_total.is_none() {
                    if let Ok(raw) = tokio::fs::read_to_string(&headers_path).await {
                        known_total = parse_content_length_from_headers(&raw);
                    }
                }
                let bytes_done = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
                if bytes_done == 0 && known_total.is_none() {
                    continue;
                }
                let speed_bps = speed_tracker.record(Instant::now(), bytes_done);
                if bytes_done == last_bytes && speed_bps.is_none() {
                    continue;
                }
                last_bytes = bytes_done;

                let (pct, eta_secs, summary) = match known_total {
                    Some(total) if total > 0 => {
                        let clamped_done = bytes_done.min(total);
                        let raw_pct = (clamped_done as f64 / total as f64) * 100.0;
                        let eta = speed_bps.and_then(|bps| {
                            if bps > 0 && total > clamped_done {
                                Some((total - clamped_done) / bps)
                            } else {
                                None
                            }
                        });
                        let s = format!(
                            "{stage}: {} / {} ({:.0}%)",
                            fmt_bytes(clamped_done),
                            fmt_bytes(total),
                            raw_pct.clamp(0.0, 100.0)
                        );
                        (Some(window.map(raw_pct)), eta, s)
                    }
                    _ => {
                        let s = format!("{stage}: {} downloaded", fmt_bytes(bytes_done));
                        (None, None, s)
                    }
                };

                tasks.update_progress(
                    task_id,
                    TaskProgress {
                        progress_pct: pct,
                        stage: Some(stage.to_string()),
                        bytes_done: Some(bytes_done),
                        bytes_total: known_total,
                        speed_bps,
                        eta_secs,
                    },
                    Some(summary),
                );
            }
        }
    };

    let stderr_text = match stderr_handle {
        Some(h) => h.await.unwrap_or_default(),
        None => String::new(),
    };
    let _ = tokio::fs::remove_file(&headers_path).await;

    if !status.success() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(if stderr_text.is_empty() {
            format!("curl failed with {status}")
        } else {
            stderr_text
        });
    }

    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| format!("rename failed: {e}"))?;
    let final_size = tokio::fs::metadata(dest).await.map(|m| m.len()).unwrap_or(0);
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(window.end),
            stage: Some(format!("Downloaded {stage}")),
            bytes_done: Some(final_size),
            bytes_total: Some(final_size),
            speed_bps: None,
            eta_secs: Some(0),
        },
        Some(format!("Downloaded {stage} ({})", fmt_bytes(final_size))),
    );
    Ok(final_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_final_content_length_after_redirects() {
        let hdrs = "HTTP/2 302 \r\nlocation: https://cdn.example/img.qcow2\r\ncontent-length: 142\r\n\r\nHTTP/2 200 \r\ncontent-type: application/octet-stream\r\nContent-Length: 524288000\r\n\r\n";
        assert_eq!(parse_content_length_from_headers(hdrs), Some(524_288_000));
    }

    #[test]
    fn ignores_redirect_only_content_length() {
        let hdrs = "HTTP/1.1 301 Moved Permanently\r\nContent-Length: 162\r\n\r\n";
        assert_eq!(parse_content_length_from_headers(hdrs), None);
    }

    #[test]
    fn maps_progress_window_proportionally() {
        let w = ProgressWindow::new(50, 80);
        assert_eq!(w.map(0.0), 50);
        assert_eq!(w.map(50.0), 65);
        assert_eq!(w.map(100.0), 80);
    }
}
