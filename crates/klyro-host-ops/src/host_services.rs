use super::host::{HostServiceInfo, binary_exists, systemd_active, systemd_last_log};
use std::path::Path;
use std::process::{Command, Stdio};

fn push_bin_service(
    list: &mut Vec<HostServiceInfo>,
    name: &str,
    label: &str,
    bins: &[&str],
    ready_detail: &str,
    missing_detail: &str,
    optional: bool,
) {
    let ok = bins.iter().any(|b| binary_exists(b));
    list.push(HostServiceInfo {
        name: name.into(),
        label: label.into(),
        state: if ok { "available".into() } else { "missing".into() },
        detail: if ok { ready_detail.into() } else { missing_detail.into() },
        installable: true,
        optional,
    });
}

pub fn probe_host_services(kvm_available: bool) -> Vec<HostServiceInfo> {
    let mut list = vec![HostServiceInfo {
        name: "klyrod".into(),
        label: "Klyro Control Plane".into(),
        state: "active".into(),
        detail: format!("pid {}", std::process::id()),
        installable: false,
        optional: false,
    }];

    list.push(HostServiceInfo {
        name: "kvm".into(),
        label: "KVM Hardware Virtualization".into(),
        state: if kvm_available {
            "available".into()
        } else {
            "missing".into()
        },
        detail: if kvm_available {
            "/dev/kvm ready".into()
        } else {
            "nested/no /dev/kvm".into()
        },
        installable: false,
        optional: false,
    });

    // Hypervisor & container runtimes (binary-based availability)
    let ch_present = binary_exists("cloud-hypervisor");
    let ch_edk2 = Path::new("/usr/share/cloud-hypervisor/CLOUDHV.fd").is_file();
    list.push(HostServiceInfo {
        name: "cloud-hypervisor".into(),
        label: "Cloud Hypervisor VMM".into(),
        state: if ch_present && ch_edk2 {
            "available".into()
        } else if ch_present {
            "inactive".into()
        } else {
            "missing".into()
        },
        detail: if ch_present && ch_edk2 {
            "binary + EDK2 UEFI (CLOUDHV.fd) ready".into()
        } else if ch_present {
            "binary ready, EDK2 UEFI firmware (CLOUDHV.fd) missing".into()
        } else {
            "not installed".into()
        },
        installable: true,
        optional: false,
    });

    push_bin_service(
        &mut list,
        "qemu",
        "QEMU / KVM VMM",
        &["qemu-system-x86_64", "qemu-system-aarch64"],
        "qemu-system binary ready",
        "not installed",
        false,
    );

    let virtiofsd_present = binary_exists("virtiofsd")
        || [
            "/usr/libexec/virtiofsd",
            "/usr/lib/virtiofsd",
            "/usr/lib/qemu/virtiofsd",
        ]
        .iter()
        .any(|p| Path::new(p).is_file());
    list.push(HostServiceInfo {
        name: "virtiofsd".into(),
        label: "VirtIO-FS Shared Folders".into(),
        state: if virtiofsd_present {
            "available".into()
        } else {
            "missing".into()
        },
        detail: if virtiofsd_present {
            "virtiofsd ready (Cloud Hypervisor mounts)".into()
        } else {
            "not installed (needed for Cloud Hypervisor host mounts)".into()
        },
        installable: true,
        optional: false,
    });

    push_bin_service(
        &mut list,
        "lxc",
        "LXC 5 Containers",
        &["lxc-start"],
        "lxc-start ready",
        "not installed",
        false,
    );

    let dnsmasq_present = klyro_sdn::find_dnsmasq_binary().is_some();
    list.push(HostServiceInfo {
        name: "dnsmasq".into(),
        label: "Internal DNS & DHCP (dnsmasq)".into(),
        state: if dnsmasq_present {
            "available".into()
        } else {
            "missing".into()
        },
        detail: if dnsmasq_present {
            "dnsmasq-base ready (nxbr0:53)".into()
        } else {
            "not installed (install dnsmasq-base)".into()
        },
        installable: true,
        optional: false,
    });

    push_bin_service(
        &mut list,
        "restic",
        "Restic Backup Engine",
        &["restic"],
        "restic ready",
        "not installed (recommended for deduplicated S3 backups)",
        false,
    );

    push_bin_service(
        &mut list,
        "logrotate",
        "Log Rotation (logrotate)",
        &["logrotate"],
        "logrotate ready",
        "not installed",
        false,
    );

    // Optional binary-only add-ons across Compute/Media, Networking, Storage, and Monitoring
    const OPTIONAL_BINS: &[(&str, &str, &[&str], &str)] = &[
        ("ffmpeg", "FFmpeg Media Transcoder", &["ffmpeg"], "ffmpeg ready"),
        ("nftables", "nftables Firewall", &["nft"], "nft ready"),
        ("wireguard", "WireGuard VPN Tools", &["wg"], "wg ready"),
        ("tcpdump", "tcpdump Packet Capture", &["tcpdump"], "tcpdump ready"),
        ("conntrack", "conntrack Flow CLI", &["conntrack"], "conntrack CLI ready"),
        ("zfs", "OpenZFS Utilities", &["zpool"], "zpool/zfs ready"),
        ("mergerfs", "MergerFS Drive Pooling", &["mergerfs"], "mergerfs ready"),
        ("snapraid", "SnapRAID Parity Sync", &["snapraid"], "snapraid ready"),
        ("rsync", "Rsync Transfer Engine", &["rsync"], "rsync + ssh ready"),
        ("rclone", "Rclone Cloud Mounts", &["rclone"], "rclone + fuse3 ready"),
        ("disk-tools", "NVMe & SMART Disk Tools", &["nvme", "smartctl"], "nvme / smartctl ready"),
        ("cryptsetup", "LUKS & Filesystem Tools", &["cryptsetup"], "cryptsetup + fsck tools ready"),
        ("nut", "NUT UPS Monitoring", &["upsc", "upsd"], "nut client/server ready"),
        ("lm-sensors", "Hardware Sensors (lm-sensors)", &["sensors"], "sensors ready"),
    ];
    for &(name, label, bins, ready_detail) in OPTIONAL_BINS {
        push_bin_service(&mut list, name, label, bins, ready_detail, "not installed", true);
    }

    // (component_name, systemd_unit, display_label, binary_hint, optional)
    const SYSTEMD_UNITS: &[(&str, &str, &str, &str, bool)] = &[
        ("containerd", "containerd", "containerd OCI", "containerd", false),
        ("avahi-daemon", "avahi-daemon", "Avahi mDNS (.local)", "avahi-daemon", false),
        ("tailscale", "tailscaled", "Tailscale / Headscale", "tailscale", true),
        ("cloudflared", "klyro-cloudflared", "Cloudflare Tunnel", "cloudflared", true),
        ("samba", "smbd", "Samba SMB File Server", "smbd", true),
        ("nfs", "nfs-server", "NFS Kernel File Server", "exportfs", true),
        ("targetcli", "rtslib-fb-targetctl", "iSCSI Target (targetcli)", "targetcli", true),
    ];
    let unit_states: Vec<Option<String>> = Command::new("systemctl")
        .arg("is-active")
        .args(SYSTEMD_UNITS.iter().map(|(_, u, _, _, _)| *u))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|line| {
                    let txt = line.trim();
                    if txt.is_empty() {
                        None
                    } else {
                        Some(txt.to_string())
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    for (idx, &(comp, unit, label, bin_hint, optional)) in SYSTEMD_UNITS.iter().enumerate() {
        let bin_ok = binary_exists(bin_hint);
        let active_state = unit_states
            .get(idx)
            .cloned()
            .flatten()
            .or_else(|| if unit_states.is_empty() { systemd_active(unit) } else { None });
        let (state, detail) = if comp == "cloudflared"
            && bin_ok
            && !Path::new("/etc/systemd/system/klyro-cloudflared.service").exists()
        {
            (
                "available".into(),
                "binary ready (add token in Networking → Apps & Domains)".into(),
            )
        } else {
            match active_state {
                Some(s) if s == "active" => ("active".into(), "systemd unit active".into()),
                Some(s) if s != "unknown" => {
                    if bin_ok {
                        let hint = if matches!(s.as_str(), "activating" | "failed") {
                            systemd_last_log(unit)
                                .map(|l| format!("systemd: {s} — {l}"))
                                .unwrap_or_else(|| format!("installed (systemd: {s})"))
                        } else {
                            format!("installed (systemd: {s})")
                        };
                        ("inactive".into(), hint)
                    } else {
                        ("missing".into(), "not installed".into())
                    }
                }
                _ => {
                    if bin_ok {
                        ("inactive".into(), "installed, not running".into())
                    } else {
                        ("missing".into(), "not installed".into())
                    }
                }
            }
        };
        list.push(HostServiceInfo {
            name: comp.into(),
            label: label.into(),
            state,
            detail,
            installable: true,
            optional,
        });
    }

    list
}

/// Returns names of all currently missing (or missing-firmware) installable components.
pub fn missing_installable_components() -> Vec<String> {
    probe_host_services(Path::new("/dev/kvm").exists())
        .into_iter()
        .filter(|s| {
            s.installable && (s.state == "missing" || (s.name == "cloud-hypervisor" && s.state == "inactive"))
        })
        .map(|s| s.name)
        .collect()
}
