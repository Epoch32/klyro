use super::installer_apps::{
    install_authelia, install_cloud_hypervisor, install_cloudflared, install_lldap,
    install_tailscale,
};
use super::progress::{ProgressWindow, run_apt_install_with_progress};
use super::TaskHub;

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
            let missing = super::host_services::missing_installable_components();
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
