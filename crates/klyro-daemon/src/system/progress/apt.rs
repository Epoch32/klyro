use super::ProgressWindow;
use crate::system::{TaskHub, TaskProgress};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub enum AptStatusEvent {
    Download { pct: f64, message: String },
    Package { pct: f64, message: String },
}

/// Parse a machine-readable line emitted by `apt-get -o APT::Status-Fd=1`.
pub fn parse_apt_status_line(line: &str) -> Option<AptStatusEvent> {
    let mut parts = line.splitn(4, ':');
    let kind = parts.next()?;
    let _subject = parts.next()?;
    let pct_str = parts.next()?;
    let msg = parts.next()?.trim().to_string();
    let pct = pct_str.trim().parse::<f64>().ok()?;
    match kind {
        "dlstatus" => Some(AptStatusEvent::Download { pct, message: msg }),
        "pmstatus" => Some(AptStatusEvent::Package { pct, message: msg }),
        _ => None,
    }
}

/// Runs `apt-get <args>` non-interactively, streaming stdout/stderr logs and mapping
/// `APT::Status-Fd=1` progress events into `window`.
pub async fn run_streamed_apt_command(
    tasks: &TaskHub,
    task_id: &str,
    args: &[String],
    window: ProgressWindow,
    base_offset: f64,
    dl_weight: f64,
) -> Result<(), String> {
    let mut child = Command::new("apt-get")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("apt-get unavailable: {e}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_handle = stderr.map(|pipe| {
        let tasks_err = tasks.clone();
        let tid_err = task_id.to_string();
        tokio::spawn(async move {
            let mut lines = BufReader::new(pipe).lines();
            let mut collected = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    tasks_err.append_log(&tid_err, trimmed.to_string(), None);
                    collected.push(trimmed.to_string());
                }
            }
            collected.join("\n")
        })
    });

    if let Some(pipe) = stdout {
        let mut lines = BufReader::new(pipe).lines();
        let mut saw_dlstatus = false;
        let mut last_stage = String::new();
        let dl_span = dl_weight * 100.0;
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(ev) = parse_apt_status_line(trimmed) {
                match ev {
                    AptStatusEvent::Download { pct, message } => {
                        saw_dlstatus = true;
                        let overall = base_offset + (pct.clamp(0.0, 100.0) * dl_weight);
                        let stage = if message.is_empty() {
                            "Downloading packages".to_string()
                        } else {
                            message
                        };
                        tasks.update_progress(
                            task_id,
                            TaskProgress {
                                progress_pct: Some(window.map(overall)),
                                stage: Some(stage.clone()),
                                ..Default::default()
                            },
                            Some(stage),
                        );
                    }
                    AptStatusEvent::Package { pct, message } => {
                        let base = if saw_dlstatus {
                            base_offset + dl_span
                        } else {
                            base_offset
                        };
                        let overall = base + (pct.clamp(0.0, 100.0) * (100.0 - base) / 100.0);
                        let stage = if message.is_empty() {
                            "Configuring packages".to_string()
                        } else {
                            message
                        };
                        if stage != last_stage {
                            tasks.append_log(task_id, stage.clone(), None);
                            last_stage = stage.clone();
                        }
                        tasks.update_progress(
                            task_id,
                            TaskProgress {
                                progress_pct: Some(window.map(overall)),
                                stage: Some(stage.clone()),
                                ..Default::default()
                            },
                            Some(stage),
                        );
                    }
                }
            } else {
                tasks.append_log(task_id, trimmed.to_string(), None);
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("apt-get wait error: {e}"))?;
    let err_out = match stderr_handle {
        Some(h) => h.await.unwrap_or_default(),
        None => String::new(),
    };

    if status.success() {
        Ok(())
    } else {
        Err(if err_out.is_empty() {
            format!("apt-get exited with {status}")
        } else {
            err_out
        })
    }
}

/// Run `apt-get update` + `apt-get install` with live streamed logs and real APT/dpkg progress.
pub async fn run_apt_install_with_progress(
    tasks: &TaskHub,
    task_id: &str,
    pkgs: &[String],
    window: ProgressWindow,
) -> Result<(), String> {
    // Phase 1: apt-get update (0..10% of the APT window)
    let update_end = window.map(10.0);
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: if window.start > 0 {
                Some(window.start)
            } else {
                None
            },
            stage: Some("Refreshing APT package lists…".into()),
            ..Default::default()
        },
        Some("Running apt-get update…".into()),
    );
    let _ = Command::new("apt-get")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["update", "-qq"])
        .output()
        .await;

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(update_end),
            stage: Some(format!("Installing {}…", pkgs.join(", "))),
            ..Default::default()
        },
        Some(format!("Installing APT packages: {}", pkgs.join(", "))),
    );

    // Phase 2: apt-get install with APT::Status-Fd=1
    let mut args = vec![
        "install".to_string(),
        "-y".to_string(),
        "--no-install-recommends".to_string(),
        "-o".to_string(),
        "APT::Status-Fd=1".to_string(),
    ];
    args.extend(pkgs.iter().cloned());

    run_streamed_apt_command(tasks, task_id, &args, window, 10.0, 0.30).await?;
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(window.end),
            stage: Some("APT packages installed".into()),
            ..Default::default()
        },
        Some(format!("Installed APT packages: {}", pkgs.join(", "))),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_apt_status_lines() {
        assert_eq!(
            parse_apt_status_line("dlstatus:2:45.50:Retrieving file 2 of 4"),
            Some(AptStatusEvent::Download {
                pct: 45.5,
                message: "Retrieving file 2 of 4".into(),
            })
        );
        assert_eq!(
            parse_apt_status_line("pmstatus:dnsmasq-base:72.00:Unpacking dnsmasq-base (amd64)"),
            Some(AptStatusEvent::Package {
                pct: 72.0,
                message: "Unpacking dnsmasq-base (amd64)".into(),
            })
        );
        assert_eq!(parse_apt_status_line("Reading package lists..."), None);
    }
}
