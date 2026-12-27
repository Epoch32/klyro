use super::progress::{ProgressWindow, download_file_with_progress};
use super::{TaskHub, TaskProgress, now_unix_ms};
use std::path::Path;

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("chmod failed for {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

pub(super) async fn install_cloud_hypervisor(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    let arch = std::env::consts::ARCH;
    let (ch_bin, remote_bin, fw_asset) = if arch == "aarch64" {
        (
            "cloud-hypervisor-static-aarch64",
            "ch-remote-static-aarch64",
            "CLOUDHV_EFI.fd",
        )
    } else {
        ("cloud-hypervisor-static", "ch-remote-static", "CLOUDHV.fd")
    };
    let ch_url = format!(
        "https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/v44.0/{ch_bin}"
    );
    let remote_url = format!(
        "https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/v44.0/{remote_bin}"
    );
    let fw_url =
        format!("https://github.com/cloud-hypervisor/edk2/releases/latest/download/{fw_asset}");

    tasks.append_log(
        task_id,
        format!("Downloading Cloud Hypervisor v44.0 + EDK2 UEFI ({fw_asset}) for {arch}…"),
        None,
    );

    let sub1 = ProgressWindow::new(win.start, win.map(60.0));
    let sub2 = ProgressWindow::new(win.map(60.0), win.map(80.0));
    let sub3 = ProgressWindow::new(win.map(80.0), win.end);

    let ch_dest = Path::new("/usr/local/bin/cloud-hypervisor");
    download_file_with_progress(tasks, task_id, &ch_url, ch_dest, "cloud-hypervisor v44.0", sub1)
        .await
        .map_err(|e| format!("cloud-hypervisor download failed: {e}"))?;
    set_mode(ch_dest, 0o755)?;

    let remote_dest = Path::new("/usr/local/bin/ch-remote");
    download_file_with_progress(tasks, task_id, &remote_url, remote_dest, "ch-remote v44.0", sub2)
        .await
        .map_err(|e| format!("ch-remote download failed: {e}"))?;
    set_mode(remote_dest, 0o755)?;

    let fw_dest = Path::new("/usr/share/cloud-hypervisor/CLOUDHV.fd");
    download_file_with_progress(tasks, task_id, &fw_url, fw_dest, fw_asset, sub3)
        .await
        .map_err(|e| format!("EDK2 firmware download failed: {e}"))?;
    set_mode(fw_dest, 0o644)?;

    tasks.append_log(
        task_id,
        "Installed /usr/local/bin/cloud-hypervisor, ch-remote, and EDK2 CLOUDHV.fd",
        None,
    );
    Ok(())
}

pub(super) async fn install_cloudflared(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    };
    let url = format!(
        "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-{arch}"
    );
    tasks.append_log(task_id, format!("Downloading cloudflared ({arch}): {url}"), None);

    let tmp_bin = Path::new("/tmp").join(format!("klyro-cloudflared-{}", now_unix_ms()));
    let dl_win = ProgressWindow::new(win.map(5.0), win.map(90.0));
    if let Err(e) = download_file_with_progress(
        tasks,
        task_id,
        &url,
        &tmp_bin,
        "cloudflared binary",
        dl_win,
    )
    .await
    {
        let _ = tokio::fs::remove_file(&tmp_bin).await;
        return Err(format!("cloudflared download failed: {e}"));
    }

    let dest = Path::new("/usr/bin/cloudflared");
    let move_res = tokio::process::Command::new("install")
        .args(["-m", "0755"])
        .arg(&tmp_bin)
        .arg(dest)
        .output()
        .await;
    let _ = tokio::fs::remove_file(&tmp_bin).await;
    match move_res {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            return Err(format!(
                "install cloudflared failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Err(e) => return Err(format!("install cloudflared failed: {e}")),
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.end),
            stage: Some("cloudflared installed".into()),
            ..Default::default()
        },
        Some("Installed /usr/bin/cloudflared".into()),
    );
    Ok(())
}

pub(super) async fn install_tailscale(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.start),
            stage: Some("Installing Tailscale APT repo & package…".into()),
            ..Default::default()
        },
        Some("Running official Tailscale installer (curl -fsSL https://tailscale.com/install.sh)…".into()),
    );
    tasks.append_log(
        task_id,
        "$ curl -fsSL https://tailscale.com/install.sh | sh",
        None,
    );

    let out = tokio::process::Command::new("sh")
        .args(["-c", "set -e; curl -fsSL https://tailscale.com/install.sh | sh"])
        .output()
        .await
        .map_err(|e| format!("tailscale install error: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stdout.lines().chain(stderr.lines()) {
        if !line.trim().is_empty() {
            tasks.append_log(task_id, line, None);
        }
    }
    if !out.status.success() {
        return Err(format!("tailscale install failed: {}", stderr.trim()));
    }

    let _ = tokio::process::Command::new("systemctl")
        .args(["enable", "--now", "tailscaled"])
        .output()
        .await;

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.end),
            stage: Some("Tailscale installed".into()),
            ..Default::default()
        },
        Some("Installed tailscale and enabled tailscaled.service".into()),
    );
    Ok(())
}
