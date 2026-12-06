use crate::system::progress::apt::{AptStatusEvent, parse_apt_status_line};
use crate::system::{TaskHub, TaskProgress};
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct AptUpgradablePkg {
    pub name: String,
    pub installed_version: String,
    pub candidate_version: String,
    pub arch: String,
    pub origin: String,
    pub security: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AptInstalledPkg {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub size_kib: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostPackagesSnapshot {
    pub upgradable: Vec<AptUpgradablePkg>,
    pub installed: Vec<AptInstalledPkg>,
    pub installed_count: usize,
    pub security_count: usize,
    pub reboot_required: bool,
    pub reboot_packages: Vec<String>,
}

const PROTECTED_PACKAGES: &[&str] = &[
    "apt",
    "base-files",
    "dpkg",
    "libc6",
    "klyro",
    "klyro-daemon",
    "openssh-server",
    "systemd",
    "systemd-sysv",
];

pub fn validate_pkg_name(raw: &str) -> Result<String, String> {
    let pkg = raw.trim().to_ascii_lowercase();
    if pkg.len() < 2 || pkg.len() > 128 {
        return Err(format!("invalid package name '{raw}'"));
    }
    let first = pkg.chars().next().unwrap_or('-');
    if !first.is_ascii_alphanumeric()
        || !pkg
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))
    {
        return Err(format!("invalid Debian package name '{raw}'"));
    }
    Ok(pkg)
}

/// Parse `apt list --upgradable` output lines like:
/// `openssl/stable-security 3.0.15-1~deb12u1 amd64 [upgradable from: 3.0.14-1~deb12u1]`
pub fn parse_apt_upgradable(raw: &str) -> Vec<AptUpgradablePkg> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Listing") || !trimmed.contains('/') {
            continue;
        }
        let Some((name_origin, rest)) = trimmed.split_once(' ') else {
            continue;
        };
        let Some((name, origin)) = name_origin.split_once('/') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(candidate) = parts.next() else {
            continue;
        };
        let arch = parts.next().unwrap_or("all").to_string();
        let installed_version = trimmed
            .split("upgradable from:")
            .nth(1)
            .map(|s| s.trim().trim_end_matches(']').to_string())
            .unwrap_or_default();
        let security = origin.to_ascii_lowercase().contains("security");
        out.push(AptUpgradablePkg {
            name: name.to_string(),
            installed_version,
            candidate_version: candidate.to_string(),
            arch,
            origin: origin.to_string(),
            security,
        });
    }
    out.sort_by(|a, b| b.security.cmp(&a.security).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Parse `dpkg-query -W -f='${Package}\t${Version}\t${Architecture}\t${Installed-Size}\t${Status}\n'`
pub fn parse_dpkg_installed(raw: &str) -> Vec<AptInstalledPkg> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || !cols[4].contains("install ok installed") {
            continue;
        }
        out.push(AptInstalledPkg {
            name: cols[0].to_string(),
            version: cols[1].to_string(),
            arch: cols[2].to_string(),
            size_kib: cols[3].trim().parse::<u64>().unwrap_or(0),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub async fn list_host_packages() -> Result<HostPackagesSnapshot, String> {
    let upg_out = Command::new("apt")
        .env("LC_ALL", "C")
        .args(["list", "--upgradable"])
        .output()
        .await
        .map_err(|e| format!("apt unavailable: {e}"))?;
    let upgradable = parse_apt_upgradable(&String::from_utf8_lossy(&upg_out.stdout));
    let security_count = upgradable.iter().filter(|p| p.security).count();

    let dpkg_out = Command::new("dpkg-query")
        .args([
            "-W",
            "-f=${Package}\t${Version}\t${Architecture}\t${Installed-Size}\t${Status}\n",
        ])
        .output()
        .await
        .ok();
    let installed = dpkg_out
        .as_ref()
        .map(|o| parse_dpkg_installed(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    let installed_count = installed.len();

    let reboot_required = Path::new("/var/run/reboot-required").exists();
    let reboot_packages = tokio::fs::read_to_string("/var/run/reboot-required.pkgs")
        .await
        .ok()
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    Ok(HostPackagesSnapshot {
        upgradable,
        installed,
        installed_count,
        security_count,
        reboot_required,
        reboot_packages,
    })
}

async fn run_streamed_apt(
    tasks: &TaskHub,
    task_id: &str,
    args: &[String],
    initial_stage: &str,
) -> Result<(), String> {
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: None,
            stage: Some(initial_stage.to_string()),
            ..Default::default()
        },
        Some(initial_stage.to_string()),
    );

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
        let mut saw_dl = false;
        let mut last_stage = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(ev) = parse_apt_status_line(trimmed) {
                match ev {
                    AptStatusEvent::Download { pct, message } => {
                        saw_dl = true;
                        let mapped = (pct.clamp(0.0, 100.0) * 0.35).round() as u8;
                        let stage = if message.is_empty() {
                            "Downloading packages".to_string()
                        } else {
                            message
                        };
                        tasks.update_progress(
                            task_id,
                            TaskProgress {
                                progress_pct: Some(mapped),
                                stage: Some(stage.clone()),
                                ..Default::default()
                            },
                            Some(stage),
                        );
                    }
                    AptStatusEvent::Package { pct, message } => {
                        let base = if saw_dl { 35.0 } else { 0.0 };
                        let mapped =
                            (base + pct.clamp(0.0, 100.0) * (100.0 - base) / 100.0).round() as u8;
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
                                progress_pct: Some(mapped.min(100)),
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

pub fn spawn_apt_refresh(tasks: TaskHub) -> String {
    let task_id = tasks.start_task("host.apt", "Refresh APT package lists", "apt-get update");
    let tid = task_id.clone();
    tokio::spawn(async move {
        tasks.append_log(&tid, "$ apt-get update", None);
        let args = vec!["update".to_string()];
        match run_streamed_apt(&tasks, &tid, &args, "Updating APT package index…").await {
            Ok(()) => tasks.finish_task(&tid, true, "APT package index updated"),
            Err(e) => tasks.finish_task(&tid, false, e),
        }
        tasks.notify_state_changed("host");
    });
    task_id
}

pub fn spawn_apt_upgrade(
    tasks: TaskHub,
    raw_packages: Vec<String>,
    full_upgrade: bool,
) -> Result<String, String> {
    let mut validated = Vec::with_capacity(raw_packages.len());
    for p in &raw_packages {
        validated.push(validate_pkg_name(p)?);
    }

    let title = if !validated.is_empty() {
        format!("Upgrade {} package(s)", validated.len())
    } else if full_upgrade {
        "Full OS distribution upgrade".to_string()
    } else {
        "Upgrade all host packages".to_string()
    };
    let target = if validated.is_empty() {
        "apt-upgrade".to_string()
    } else {
        validated.join(", ")
    };

    let task_id = tasks.start_task("host.apt", title, target);
    let tid = task_id.clone();
    tokio::spawn(async move {
        let mut args = if !validated.is_empty() {
            let mut a = vec![
                "install".into(),
                "-y".into(),
                "--only-upgrade".into(),
                "-o".into(),
                "Dpkg::Options::=--force-confdef".into(),
                "-o".into(),
                "Dpkg::Options::=--force-confold".into(),
                "-o".into(),
                "APT::Status-Fd=1".into(),
            ];
            a.extend(validated.clone());
            a
        } else {
            vec![
                if full_upgrade { "dist-upgrade" } else { "upgrade" }.into(),
                "-y".into(),
                "-o".into(),
                "Dpkg::Options::=--force-confdef".into(),
                "-o".into(),
                "Dpkg::Options::=--force-confold".into(),
                "-o".into(),
                "APT::Status-Fd=1".into(),
            ]
        };

        tasks.append_log(&tid, format!("$ apt-get {}", args.join(" ")), None);
        if validated.is_empty() {
            let _ = run_streamed_apt(
                &tasks,
                &tid,
                &["update".to_string()],
                "Refreshing APT package lists…",
            )
            .await;
        }
        match run_streamed_apt(&tasks, &tid, &args, "Upgrading host packages…").await {
            Ok(()) => {
                let msg = if validated.is_empty() {
                    "Host packages upgraded cleanly".to_string()
                } else {
                    format!("Upgraded {}", validated.join(", "))
                };
                tasks.finish_task(&tid, true, msg);
            }
            Err(e) => tasks.finish_task(&tid, false, e),
        }
        // Clear args warning if needed
        let _ = &mut args;
        tasks.notify_state_changed("host");
    });
    Ok(task_id)
}

pub fn spawn_apt_manage(
    tasks: TaskHub,
    action: &str,
    raw_packages: Vec<String>,
) -> Result<String, String> {
    if !matches!(action, "install" | "remove" | "autoremove") {
        return Err(format!(
            "invalid action '{action}' (expected install, remove, or autoremove)"
        ));
    }

    let mut validated = Vec::with_capacity(raw_packages.len());
    for p in &raw_packages {
        let name = validate_pkg_name(p)?;
        if action == "remove" && PROTECTED_PACKAGES.contains(&name.as_str()) {
            return Err(format!(
                "refusing to remove critical system package '{name}'"
            ));
        }
        validated.push(name);
    }

    if action != "autoremove" && validated.is_empty() {
        return Err("at least one package name is required".into());
    }

    let title = match action {
        "install" => format!("Install {}", validated.join(", ")),
        "remove" => format!("Remove {}", validated.join(", ")),
        _ => "Autoremove unused APT packages".to_string(),
    };
    let target = if validated.is_empty() {
        "autoremove".to_string()
    } else {
        validated.join(", ")
    };

    let task_id = tasks.start_task("host.apt", title, target);
    let tid = task_id.clone();
    let act = action.to_string();

    tokio::spawn(async move {
        if act == "install" {
            let _ = run_streamed_apt(
                &tasks,
                &tid,
                &["update".to_string()],
                "Refreshing APT package lists…",
            )
            .await;
        }
        let mut args = vec![act.clone(), "-y".into(), "-o".into(), "APT::Status-Fd=1".into()];
        if act == "install" {
            args.push("--no-install-recommends".into());
        }
        args.extend(validated.clone());
        tasks.append_log(&tid, format!("$ apt-get {}", args.join(" ")), None);

        let stage = match act.as_str() {
            "install" => format!("Installing {}…", validated.join(", ")),
            "remove" => format!("Removing {}…", validated.join(", ")),
            _ => "Removing unused packages…".to_string(),
        };
        match run_streamed_apt(&tasks, &tid, &args, &stage).await {
            Ok(()) => {
                let done = match act.as_str() {
                    "install" => format!("Installed {}", validated.join(", ")),
                    "remove" => format!("Removed {}", validated.join(", ")),
                    _ => "Autoremove completed".to_string(),
                };
                tasks.finish_task(&tid, true, done);
            }
            Err(e) => tasks.finish_task(&tid, false, e),
        }
        tasks.notify_state_changed("host");
    });

    Ok(task_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_apt_upgradable_lines() {
        let raw = "Listing...\nopenssl/bookworm-security 3.0.15-1~deb12u1 amd64 [upgradable from: 3.0.14-1~deb12u1]\ncurl/bookworm 7.88.1-10+deb12u8 amd64 [upgradable from: 7.88.1-10+deb12u7]\n";
        let list = parse_apt_upgradable(raw);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "openssl");
        assert!(list[0].security);
        assert_eq!(list[0].installed_version, "3.0.14-1~deb12u1");
        assert_eq!(list[0].candidate_version, "3.0.15-1~deb12u1");
        assert_eq!(list[1].name, "curl");
        assert!(!list[1].security);
    }

    #[test]
    fn validates_debian_package_names() {
        assert_eq!(validate_pkg_name("htop").unwrap(), "htop");
        assert_eq!(validate_pkg_name("g++").unwrap(), "g++");
        assert!(validate_pkg_name("-rf").is_err());
        assert!(validate_pkg_name("foo;bar").is_err());
    }
}
