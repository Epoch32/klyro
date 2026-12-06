use super::{SpeedTracker, fmt_bytes};
use crate::system::{TaskHub, TaskProgress};
use std::collections::HashMap;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Parse a size token like `12.4 MiB`, `450.0 KiB`, `1.2 GB`, `8192 B` into bytes.
pub fn parse_human_bytes(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let idx = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let num: f64 = s[..idx].trim().parse().ok()?;
    let unit = s[idx..].trim().to_ascii_lowercase();
    let mult = match unit.as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1_000.0,
        "kib" => 1_024.0,
        "m" | "mb" => 1_000_000.0,
        "mib" => 1_048_576.0,
        "g" | "gb" => 1_000_000_000.0,
        "gib" => 1_073_741_824.0,
        _ => return None,
    };
    Some((num * mult).round() as u64)
}

/// Parse a `ctr images pull` status line like:
/// `sha256:abc123... downloading |---| 12.4 MiB/45.2 MiB` or `sha256:abc... done |---| 45.2 MiB/45.2 MiB`
pub fn parse_ctr_layer_line(line: &str) -> Option<(String, u64, u64, bool)> {
    let trimmed = line.trim();
    if !trimmed.starts_with("sha256:")
        && !trimmed.starts_with("layer-")
        && !trimmed.starts_with("manifest-")
        && !trimmed.starts_with("config-")
    {
        return None;
    }
    let digest = trimmed.split_whitespace().next()?.to_string();
    let done = trimmed.contains(" done ") || trimmed.ends_with(" done");
    let slash_idx = trimmed.rfind('/')?;
    let after = trimmed[slash_idx + 1..].trim();
    let total_str = take_size_token(after);
    let total = parse_human_bytes(total_str)?;
    let before = trimmed[..slash_idx].trim_end();
    let done_str = take_trailing_size_token(before);
    let current = parse_human_bytes(done_str).unwrap_or(if done { total } else { 0 });
    Some((digest, current.min(total), total, done))
}

fn take_size_token(s: &str) -> &str {
    let mut parts = s.split_whitespace();
    let Some(first) = parts.next() else {
        return "";
    };
    if first.chars().last().is_some_and(|c| c.is_ascii_alphabetic()) {
        return first;
    }
    if let Some(second) = parts.next() {
        let end = (second.as_ptr() as usize + second.len()) - s.as_ptr() as usize;
        return &s[..end];
    }
    first
}

fn take_trailing_size_token(s: &str) -> &str {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let Some(&last) = tokens.last() else {
        return "";
    };
    if last.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return last;
    }
    if tokens.len() >= 2 {
        let prev = tokens[tokens.len() - 2];
        let start = prev.as_ptr() as usize - s.as_ptr() as usize;
        return &s[start..];
    }
    last
}

/// Pull an OCI image with `ctr`, streaming live output and aggregating real layer bytes.
pub async fn run_ctr_pull_with_progress(
    tasks: &TaskHub,
    task_id: &str,
    oci_ref: &str,
) -> Result<(), String> {
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: None,
            stage: Some("Resolving OCI manifest…".into()),
            ..Default::default()
        },
        Some(format!("Pulling {oci_ref}…")),
    );

    let mut child = Command::new("ctr")
        .args(["-n", "klyro", "images", "pull", oci_ref])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ctr not available: {e}"))?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(bool, String)>();

    if let Some(pipe) = child.stdout.take() {
        let tx_out = tx.clone();
        tokio::spawn(async move {
            stream_cr_lf_lines(pipe, false, tx_out).await;
        });
    }
    if let Some(pipe) = child.stderr.take() {
        let tx_err = tx.clone();
        tokio::spawn(async move {
            stream_cr_lf_lines(pipe, true, tx_err).await;
        });
    }
    drop(tx);

    let mut layers: HashMap<String, (u64, u64, bool)> = HashMap::new();
    let mut speed_tracker = SpeedTracker::new();
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut err_lines: Vec<String> = Vec::new();

    while let Some((is_err, raw_line)) = rx.recv().await {
        let line = strip_ansi(&raw_line).trim().to_string();
        if line.is_empty() {
            continue;
        }
        if let Some((digest, done_b, total_b, is_done)) = parse_ctr_layer_line(&line) {
            layers.insert(digest, (done_b, total_b, is_done));
            if last_emit.elapsed() >= Duration::from_millis(200) {
                last_emit = Instant::now();
                let sum_done: u64 = layers.values().map(|v| v.0).sum();
                let sum_total: u64 = layers.values().map(|v| v.1).sum();
                let done_count = layers.values().filter(|v| v.2).count();
                let total_count = layers.len();
                let speed_bps = speed_tracker.record(Instant::now(), sum_done);
                let pct = if sum_total > 0 {
                    Some(
                        ((sum_done as f64 / sum_total as f64) * 100.0)
                            .round()
                            .clamp(0.0, 99.0) as u8,
                    )
                } else {
                    None
                };
                let eta_secs = speed_bps.and_then(|bps| {
                    if bps > 0 && sum_total > sum_done {
                        Some((sum_total - sum_done) / bps)
                    } else {
                        None
                    }
                });
                let stage = format!("Pulling layers ({done_count}/{total_count})");
                let summary = if sum_total > 0 {
                    format!("{stage} — {} / {}", fmt_bytes(sum_done), fmt_bytes(sum_total))
                } else {
                    stage.clone()
                };
                tasks.update_progress(
                    task_id,
                    TaskProgress {
                        progress_pct: pct,
                        stage: Some(stage),
                        bytes_done: Some(sum_done),
                        bytes_total: if sum_total > 0 { Some(sum_total) } else { None },
                        speed_bps,
                        eta_secs,
                    },
                    Some(summary),
                );
            }
        } else {
            if is_err {
                err_lines.push(line.clone());
            }
            if line.to_ascii_lowercase().contains("unpacking") {
                tasks.update_progress(
                    task_id,
                    TaskProgress {
                        progress_pct: None,
                        stage: Some("Unpacking OCI image…".into()),
                        ..Default::default()
                    },
                    Some("Unpacking OCI layers…".into()),
                );
            }
            tasks.append_log(task_id, line, None);
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("ctr wait error: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        let err = err_lines.join("\n");
        Err(if err.is_empty() {
            format!("ctr exited with {status}")
        } else {
            err
        })
    }
}

async fn stream_cr_lf_lines<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    is_err: bool,
    tx: tokio::sync::mpsc::UnboundedSender<(bool, String)>,
) {
    let mut buf = [0u8; 4096];
    let mut pending = String::new();
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        pending.push_str(&String::from_utf8_lossy(&buf[..n]));
        while let Some(pos) = pending.find(['\n', '\r']) {
            let line = pending[..pos].to_string();
            pending.drain(..=pos);
            if !line.trim().is_empty() {
                let _ = tx.send((is_err, line));
            }
        }
    }
    if !pending.trim().is_empty() {
        let _ = tx.send((is_err, pending));
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ctr_layer_lines() {
        let line = "sha256:9f86d081884c downloading |++++++++------------| 12.5 MiB/50.0 MiB";
        let (digest, done, total, finished) = parse_ctr_layer_line(line).expect("parsed");
        assert_eq!(digest, "sha256:9f86d081884c");
        assert!(!finished);
        assert_eq!(total, 52_428_800);
        assert_eq!(done, 13_107_200);
    }
}
