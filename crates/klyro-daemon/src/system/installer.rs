use super::host::read_hostname;
use super::progress::{
    ProgressWindow, download_file_with_progress, run_apt_install_with_progress,
};
use super::{TaskHub, TaskProgress, configure_sso_files_and_start, now_unix_ms};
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

/// Spawns a background installation task for one or all missing appliance components on Debian/Linux.
pub fn spawn_component_install(tasks: TaskHub, component: String) -> Result<String, String> {
    let normalized = component.trim().to_ascii_lowercase();
    let valid = matches!(
        normalized.as_str(),
        "all"
            | "all-missing"
            | "cloud-hypervisor"
            | "authelia"
            | "lldap"
            | "caddy"
            | "caddy-cloudflare"
            | "avahi-daemon"
            | "qemu"
            | "virtiofsd"
            | "lxc"
            | "containerd"
            | "ffmpeg"
            | "dnsmasq"
            | "nftables"
            | "tcpdump"
            | "conntrack"
            | "disk-tools"
            | "cryptsetup"
            | "rclone"
            | "wireguard"
            | "cloudflared"
            | "tailscale"
    ) || super::nas::nas_component_spec(normalized.as_str()).is_some()
        || super::observatory::observatory_component_spec(normalized.as_str()).is_some();
    if !valid {
        return Err(format!(
            "unknown component '{component}'"
        ));
    }

    let title = if normalized == "all" {
        "Install core Klyro appliance stack".to_string()
    } else if normalized == "all-missing" {
        "Install all missing appliance components".to_string()
    } else {
        format!("Install component '{normalized}'")
    };
    let task_id = tasks.start_task("host.install", title, &normalized);
    let task_id_clone = task_id.clone();

    tokio::spawn(async move {
        let owned_targets: Vec<String> = if normalized == "all" {
            vec![
                "cloud-hypervisor".into(),
                "virtiofsd".into(),
                "qemu".into(),
                "lxc".into(),
                "dnsmasq".into(),
                "containerd".into(),
                "caddy".into(),
                "avahi-daemon".into(),
                "authelia".into(),
            ]
        } else if normalized == "all-missing" {
            let missing = super::host::missing_installable_components();
            if missing.is_empty() {
                tasks.finish_task(
                    &task_id_clone,
                    true,
                    "All appliance components are already installed",
                );
                return;
            }
            missing
        } else {
            vec![normalized.clone()]
        };
        let targets: Vec<&str> = owned_targets.iter().map(String::as_str).collect();

        let mut apt_pkgs: Vec<String> = Vec::new();
        let mut enable_units: Vec<&str> = Vec::new();
        let mut want_ch = false;
        let mut want_authelia = false;
        let mut want_lldap = false;
        let mut want_caddy_cf = false;
        let mut want_cloudflared = false;
        let mut want_tailscale = false;

        for t in &targets {
            match *t {
                "cloud-hypervisor" => want_ch = true,
                "authelia" => want_authelia = true,
                "lldap" => want_lldap = true,
                "caddy-cloudflare" => want_caddy_cf = true,
                "cloudflared" => want_cloudflared = true,
                "tailscale" => want_tailscale = true,
                "caddy" => {
                    apt_pkgs.push("caddy".into());
                    enable_units.push("caddy");
                }
                "avahi-daemon" => {
                    apt_pkgs.extend(["avahi-daemon".into(), "libnss-mdns".into()]);
                    enable_units.push("avahi-daemon");
                }
                "qemu" => apt_pkgs.extend([
                    "qemu-system-x86".into(),
                    "qemu-utils".into(),
                    "ovmf".into(),
                ]),
                "virtiofsd" => apt_pkgs.push("virtiofsd".into()),
                "lxc" => apt_pkgs.push("lxc".into()),
                "ffmpeg" => apt_pkgs.push("ffmpeg".into()),
                "dnsmasq" => apt_pkgs.push("dnsmasq-base".into()),
                "tcpdump" => apt_pkgs.push("tcpdump".into()),
                "conntrack" => apt_pkgs.push("conntrack".into()),
                "nftables" => {
                    apt_pkgs.push("nftables".into());
                    enable_units.push("nftables");
                }
                "disk-tools" => apt_pkgs.extend(["nvme-cli".into(), "smartmontools".into()]),
                "cryptsetup" => apt_pkgs.extend([
                    "cryptsetup".into(),
                    "gdisk".into(),
                    "xfsprogs".into(),
                    "btrfs-progs".into(),
                    "exfatprogs".into(),
                ]),
                "rclone" => apt_pkgs.extend(["rclone".into(), "fuse3".into()]),
                "wireguard" => apt_pkgs.extend(["wireguard-tools".into(), "qrencode".into()]),
                "containerd" => {
                    apt_pkgs.push("containerd".into());
                    enable_units.push("containerd");
                }
                other => {
                    if let Some((pkgs, units)) = super::nas::nas_component_spec(other)
                        .or_else(|| super::observatory::observatory_component_spec(other))
                    {
                        apt_pkgs.extend(pkgs.iter().map(|s| (*s).to_string()));
                        enable_units.extend(units.iter().copied());
                    }
                }
            }
        }

        // Allocate real proportional progress windows across ONLY the selected phases.
        let apt_w: u16 = if !apt_pkgs.is_empty() { 50 } else { 0 };
        let ch_w: u16 = if want_ch { 25 } else { 0 };
        let auth_w: u16 = if want_authelia { 25 } else { 0 };
        let lldap_w: u16 = if want_lldap { 25 } else { 0 };
        let caddy_cf_w: u16 = if want_caddy_cf { 25 } else { 0 };
        let cf_w: u16 = if want_cloudflared { 25 } else { 0 };
        let ts_w: u16 = if want_tailscale { 25 } else { 0 };
        let total_w = (apt_w + ch_w + auth_w + lldap_w + caddy_cf_w + cf_w + ts_w).max(1);
        let mut cursor: u16 = 0;
        let mut next_window = |weight: u16| -> ProgressWindow {
            let start = ((cursor * 100) / total_w) as u8;
            cursor += weight;
            let end = ((cursor * 100) / total_w).min(100) as u8;
            ProgressWindow::new(start, end)
        };

        let mut failed: Vec<String> = Vec::new();

        // 1. Debian APT packages (real APT::Status-Fd progress + streamed logs)
        if !apt_pkgs.is_empty() {
            let win = next_window(apt_w);
            tasks.append_log(
                &task_id_clone,
                format!("$ apt-get update && apt-get install -y {}", apt_pkgs.join(" ")),
                None,
            );
            match run_apt_install_with_progress(&tasks, &task_id_clone, &apt_pkgs, win).await {
                Ok(()) => {
                    for u in &enable_units {
                        let _ = tokio::process::Command::new("systemctl")
                            .args(["enable", "--now", u])
                            .output()
                            .await;
                    }
                }
                Err(err) => {
                    tasks.append_log(&task_id_clone, err.clone(), None);
                    failed.push(format!("apt-get failed: {err}"));
                }
            }
        }

        // 2. Cloud Hypervisor static VMM + ch-remote + EDK2 UEFI firmware (real byte downloads)
        if want_ch {
            let win = next_window(ch_w);
            if let Err(err) = install_cloud_hypervisor(&tasks, &task_id_clone, win).await {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        // 3. Official Authelia release binary (real byte download + extract + systemd unit)
        if want_authelia {
            let win = next_window(auth_w);
            if let Err(err) = install_authelia(&tasks, &task_id_clone, win).await {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        // 4. Official LLDAP lightweight LDAP server + lldap_set_password
        if want_lldap {
            let win = next_window(lldap_w);
            if let Err(err) = install_lldap(&tasks, &task_id_clone, win).await {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        // 5. Official Caddy binary pre-built with caddy-dns/cloudflare
        if want_caddy_cf {
            let win = next_window(caddy_cf_w);
            if let Err(err) =
                super::installer_caddy::install_caddy_cloudflare(&tasks, &task_id_clone, win).await
            {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        // 6. Official Cloudflare Tunnel (`cloudflared`) static release binary
        if want_cloudflared {
            let win = next_window(cf_w);
            if let Err(err) = install_cloudflared(&tasks, &task_id_clone, win).await {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        // 7. Official Tailscale / Headscale mesh client (`tailscale` + `tailscaled`)
        if want_tailscale {
            let win = next_window(ts_w);
            if let Err(err) = install_tailscale(&tasks, &task_id_clone, win).await {
                tasks.append_log(&task_id_clone, err.clone(), None);
                failed.push(err);
            }
        }

        if failed.is_empty() {
            tasks.finish_task(
                &task_id_clone,
                true,
                format!("Installed {} cleanly", targets.join(", ")),
            );
        } else {
            tasks.finish_task(&task_id_clone, false, failed.join("; "));
        }
        tasks.notify_state_changed("host");
    });

    Ok(task_id)
}

async fn install_cloud_hypervisor(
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

async fn install_authelia(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    let deb_arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "amd64"
    };

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: if win.start > 0 { Some(win.start) } else { None },
            stage: Some("Resolving latest Authelia release…".into()),
            ..Default::default()
        },
        Some(format!("Resolving latest official Authelia ({deb_arch}) release…")),
    );
    tasks.append_log(
        task_id,
        format!("Resolving latest official Authelia ({deb_arch}) release from GitHub…"),
        None,
    );

    let resolve_script = format!(
        r#"curl -fsSL https://api.github.com/repos/authelia/authelia/releases/latest \
  | grep -oE "https://github.com/authelia/authelia/releases/download/[^\"']+linux-{deb_arch}\.tar\.gz" \
  | grep -v -E 'musl|fips' | head -n 1 || true"#
    );
    let resolved = tokio::process::Command::new("sh")
        .args(["-c", &resolve_script])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let url = if resolved.starts_with("https://") {
        resolved
    } else {
        format!(
            "https://github.com/authelia/authelia/releases/download/v4.39.15/authelia-v4.39.15-linux-{deb_arch}.tar.gz"
        )
    };
    tasks.append_log(task_id, format!("Downloading {url}"), None);

    let tmp_dir = Path::new("/tmp").join(format!("klyro-authelia-{}", now_unix_ms()));
    let tarball = tmp_dir.join("authelia.tar.gz");
    let dl_win = ProgressWindow::new(win.map(5.0), win.map(80.0));

    let dl_res = download_file_with_progress(
        tasks,
        task_id,
        &url,
        &tarball,
        "Authelia release archive",
        dl_win,
    )
    .await;
    if let Err(e) = dl_res {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(format!("authelia download failed: {e}"));
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.map(85.0)),
            stage: Some("Extracting and installing Authelia…".into()),
            ..Default::default()
        },
        Some("Extracting Authelia archive and configuring systemd unit…".into()),
    );

    let tmp_str = tmp_dir.to_string_lossy();
    let install_script = format!(
        r#"set -e
TMP_DIR="{tmp_str}"
trap 'rm -rf "$TMP_DIR"' EXIT
tar -xzf "$TMP_DIR/authelia.tar.gz" -C "$TMP_DIR"
BIN=$(find "$TMP_DIR" -maxdepth 2 -type f -name 'authelia*' ! -name '*.tar.gz' ! -name '*.sha256' | head -n 1)
if [ -z "$BIN" ]; then
  echo "authelia binary not found in archive" >&2
  exit 1
fi
mkdir -p /usr/local/bin /etc/authelia /var/lib/authelia
install -m 0755 "$BIN" /usr/local/bin/authelia
ln -sf /usr/local/bin/authelia /usr/bin/authelia
"#
    );

    let out = tokio::process::Command::new("sh")
        .args(["-c", &install_script])
        .output()
        .await
        .map_err(|e| format!("authelia install error: {e}"))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("authelia install failed: {err}"));
    }

    if !Path::new("/lib/systemd/system/authelia.service").exists()
        && !Path::new("/etc/systemd/system/authelia.service").exists()
    {
        super::sso::ensure_authelia_systemd_unit()?;
        let _ = tokio::process::Command::new("systemctl")
            .arg("daemon-reload")
            .output()
            .await;
    }

    tasks.append_log(
        task_id,
        "Installed /usr/local/bin/authelia and authelia.service",
        None,
    );

    if !Path::new("/etc/authelia/configuration.yml").exists() {
        let host_name = read_hostname();
        let initial_pw = format!("Klyro-{}!", now_unix_ms() % 1_000_000);
        tasks.update_progress(
            task_id,
            TaskProgress {
                progress_pct: Some(win.map(92.0)),
                stage: Some("Bootstrapping Authelia + Caddy SSO…".into()),
                ..Default::default()
            },
            Some(format!("Bootstrapping default SSO for {host_name}.local…")),
        );
        tasks.append_log(
            task_id,
            format!(
                "Bootstrapping default Authelia + Caddy SSO for {host_name}.local (admin / {initial_pw})"
            ),
            None,
        );
        if let Err(e) = configure_sso_files_and_start(&host_name, "admin", "", &initial_pw).await {
            tasks.append_log(task_id, format!("SSO auto-bootstrap note: {e}"), None);
        } else {
            tasks.append_log(
                task_id,
                format!("Authelia & Caddy active for https://{host_name}.local"),
                None,
            );
        }
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.end),
            stage: Some("Authelia installed".into()),
            ..Default::default()
        },
        None,
    );
    Ok(())
}

async fn install_lldap(
    tasks: &TaskHub,
    task_id: &str,
    win: ProgressWindow,
) -> Result<(), String> {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    };
    let url = format!(
        "https://github.com/lldap/lldap/releases/latest/download/{arch}-lldap.tar.gz"
    );
    tasks.append_log(task_id, format!("Downloading LLDAP ({arch}): {url}"), None);

    let tmp_dir = Path::new("/tmp").join(format!("klyro-lldap-{}", now_unix_ms()));
    let tarball = tmp_dir.join("lldap.tar.gz");
    let dl_win = ProgressWindow::new(win.map(5.0), win.map(82.0));
    if let Err(e) =
        download_file_with_progress(tasks, task_id, &url, &tarball, "LLDAP release archive", dl_win)
            .await
    {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(format!("lldap download failed: {e}"));
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.map(88.0)),
            stage: Some("Installing lldap + lldap_set_password…".into()),
            ..Default::default()
        },
        Some("Extracting lldap binaries into /usr/local/bin…".into()),
    );

    let tmp_str = tmp_dir.to_string_lossy();
    let script = format!(
        r#"set -e
TMP_DIR="{tmp_str}"
trap 'rm -rf "$TMP_DIR"' EXIT
tar -xzf "$TMP_DIR/lldap.tar.gz" -C "$TMP_DIR"
MAIN_BIN=$(find "$TMP_DIR" -type f -name 'lldap' | head -n 1)
PW_BIN=$(find "$TMP_DIR" -type f -name 'lldap_set_password' | head -n 1)
if [ -z "$MAIN_BIN" ]; then
  echo "lldap binary not found in archive" >&2
  exit 1
fi
mkdir -p /usr/local/bin /etc/lldap /var/lib/lldap
install -m 0755 "$MAIN_BIN" /usr/local/bin/lldap
ln -sf /usr/local/bin/lldap /usr/bin/lldap
if [ -n "$PW_BIN" ]; then
  install -m 0755 "$PW_BIN" /usr/local/bin/lldap_set_password
  ln -sf /usr/local/bin/lldap_set_password /usr/bin/lldap_set_password
fi
"#
    );
    let out = tokio::process::Command::new("sh")
        .args(["-c", &script])
        .output()
        .await
        .map_err(|e| format!("lldap install error: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "lldap install failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    if !Path::new("/lib/systemd/system/lldap.service").exists()
        && !Path::new("/etc/systemd/system/lldap.service").exists()
    {
        super::authelia::lldap::ensure_lldap_systemd_unit(Path::new("/usr/local/bin/lldap"))?;
        let _ = tokio::process::Command::new("systemctl")
            .arg("daemon-reload")
            .output()
            .await;
    }

    tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(win.end),
            stage: Some("LLDAP installed".into()),
            ..Default::default()
        },
        Some("Installed /usr/local/bin/lldap and lldap_set_password".into()),
    );
    Ok(())
}

async fn install_cloudflared(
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

async fn install_tailscale(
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
