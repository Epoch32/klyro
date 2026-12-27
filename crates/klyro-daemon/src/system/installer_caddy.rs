use super::progress::{ProgressWindow, download_file_with_progress};
use super::routes_tls::restart_caddy_checked;
use super::{TaskHub, TaskProgress, now_unix_ms};
use std::path::Path;

/// Downloads and installs Caddy pre-built with `github.com/caddy-dns/cloudflare` from
/// Caddy's official build API, verifies the module, preserves existing config, and restarts Caddy.
pub(crate) async fn install_caddy_cloudflare(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    };
    let url = format!(
        "https://caddyserver.com/api/download?os=linux&arch={arch}&p=github.com/caddy-dns/cloudflare"
    );

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.start),
            stage: Some("Downloading Caddy with Cloudflare DNS-01 module…".into()),
            ..Default::default()
        },
        Some(format!("Downloading official Caddy ({arch}) + caddy-dns/cloudflare…")),
    );
    tasks.append_log(task_id, format!("Downloading {url}"), None);

    let tmp_bin = Path::new("/tmp").join(format!("klyro-caddy-cf-{}", now_unix_ms()));
    let dl_win = ProgressWindow::new(win.map(5.0), win.map(78.0));
    if let Err(e) = download_file_with_progress(
        tasks,
        task_id,
        &url,
        &tmp_bin,
        "Caddy + Cloudflare DNS plugin",
        dl_win,
    )
    .await
    {
        let _ = tokio::fs::remove_file(&tmp_bin).await;
        return Err(format!("caddy-cloudflare download failed: {e}"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod downloaded caddy failed: {e}"))?;
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.map(82.0)),
            stage: Some("Verifying dns.providers.cloudflare module…".into()),
            ..Default::default()
        },
        None,
    );

    let mods = tokio::process::Command::new(&tmp_bin)
        .arg("list-modules")
        .output()
        .await
        .map_err(|e| format!("failed to verify downloaded caddy binary: {e}"))?;
    let mods_out = String::from_utf8_lossy(&mods.stdout);
    if !mods.status.success()
        || !mods_out
            .lines()
            .any(|l| l.trim() == "dns.providers.cloudflare")
    {
        let _ = tokio::fs::remove_file(&tmp_bin).await;
        return Err(
            "downloaded Caddy binary did not contain dns.providers.cloudflare module".into(),
        );
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.map(90.0)),
            stage: Some("Installing binary and restarting caddy.service…".into()),
            ..Default::default()
        },
        None,
    );

    let tmp_str = tmp_bin.to_string_lossy();
    let install_script = format!(
        r#"set -e
TMP_BIN="{tmp_str}"
trap 'rm -f "$TMP_BIN"' EXIT
systemctl stop caddy >/dev/null 2>&1 || true
if [ -f /usr/bin/caddy ] && [ ! -f /usr/bin/caddy.stock.bak ]; then
  cp -a /usr/bin/caddy /usr/bin/caddy.stock.bak
fi
install -m 0755 "$TMP_BIN" /usr/bin/caddy
if command -v setcap >/dev/null 2>&1; then
  setcap cap_net_bind_service=+ep /usr/bin/caddy || true
fi
"#
    );
    let out = tokio::process::Command::new("sh")
        .args(["-c", &install_script])
        .output()
        .await
        .map_err(|e| format!("install caddy-cloudflare failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "install caddy-cloudflare failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    if Path::new("/etc/caddy/Caddyfile").exists() {
        restart_caddy_checked().await?;
    }

    tasks.append_log(
        task_id,
        "Installed Caddy with dns.providers.cloudflare and restarted caddy.service",
        None,
    );
    tasks.notify_state_changed("networking");
    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.end),
            stage: Some("Caddy + Cloudflare DNS-01 ready".into()),
            ..Default::default()
        },
        None,
    );
    Ok(())
}
