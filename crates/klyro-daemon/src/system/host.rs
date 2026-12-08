use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};

/* -------------------------------------------------------------------------- */
/* Real Host Hardware, NICs, Storage & Service Introspection                  */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
pub struct HostServiceInfo {
    pub name: String,
    pub label: String,
    pub state: String, // "active" | "inactive" | "available" | "missing"
    pub detail: String,
    pub installable: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostInterfaceInfo {
    pub name: String,
    pub state: String,
    pub mac: String,
    pub ipv4: Vec<String>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub is_bridge: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoragePoolInfo {
    pub name: String,
    pub mountpoint: String,
    pub fstype: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    pub used_pct: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostSnapshot {
    pub hostname: String,
    pub os_name: String,
    pub kernel: String,
    pub arch: String,
    pub uptime_secs: u64,
    pub load_avg: [f64; 3],
    pub cpu_model: String,
    pub cpu_cores: usize,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub mem_avail_bytes: u64,
    pub kvm_available: bool,
    pub services: Vec<HostServiceInfo>,
    pub interfaces: Vec<HostInterfaceInfo>,
    pub storage_pools: Vec<StoragePoolInfo>,
}

impl HostSnapshot {
    pub fn collect() -> Self {
        let hostname = read_hostname();
        let os_name = read_os_pretty_name();
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "linux".into());
        let arch = std::env::consts::ARCH.to_string();
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .map(|v| v as u64)
            .unwrap_or(0);
        let load_avg = read_load_avg();
        let (cpu_model, cpu_cores) = read_cpu_info();
        let (mem_total_bytes, mem_avail_bytes) = read_mem_info();
        let mem_used_bytes = mem_total_bytes.saturating_sub(mem_avail_bytes);
        let kvm_available = Path::new("/dev/kvm").exists();
        let services = probe_host_services(kvm_available);
        let interfaces = probe_host_interfaces();
        let storage_pools = probe_storage_pools();

        Self {
            hostname,
            os_name,
            kernel,
            arch,
            uptime_secs,
            load_avg,
            cpu_model,
            cpu_cores,
            mem_total_bytes,
            mem_used_bytes,
            mem_avail_bytes,
            kvm_available,
            services,
            interfaces,
            storage_pools,
        }
    }
}

pub(crate) fn read_hostname() -> String {
    if let Ok(s) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(s) = fs::read_to_string("/etc/hostname") {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "klyro-node".into()
}

fn read_os_pretty_name() -> String {
    if let Ok(raw) = fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                return rest.trim().trim_matches('"').to_string();
            }
        }
    }
    "Linux".into()
}

fn read_load_avg() -> [f64; 3] {
    let Ok(raw) = fs::read_to_string("/proc/loadavg") else {
        return [0.0, 0.0, 0.0];
    };
    let mut parts = raw.split_whitespace();
    let l1 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    [l1, l5, l15]
}

fn read_cpu_info() -> (String, usize) {
    let Ok(raw) = fs::read_to_string("/proc/cpuinfo") else {
        return ("Unknown CPU".into(), 1);
    };
    let mut model = String::new();
    let mut cores = 0usize;
    for line in raw.lines() {
        if line.starts_with("processor") {
            cores += 1;
        } else if model.is_empty()
            && let Some(val) = line
                .strip_prefix("model name")
                .or_else(|| line.strip_prefix("Hardware"))
                .and_then(|r| r.split_once(':'))
                .map(|(_, v)| v.trim())
        {
            model = val.to_string();
        }
    }
    if model.is_empty() {
        model = format!("{} CPU", std::env::consts::ARCH);
    }
    (model, cores.max(1))
}

fn read_mem_info() -> (u64, u64) {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return (0, 0);
    };
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    let mut free_kb = 0u64;
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => total_kb = val,
            "MemAvailable:" => avail_kb = val,
            "MemFree:" => free_kb = val,
            _ => {}
        }
    }
    let avail = if avail_kb > 0 { avail_kb } else { free_kb };
    (total_kb * 1024, avail * 1024)
}

pub(crate) fn systemd_last_log(unit: &str) -> Option<String> {
    let out = Command::new("journalctl")
        .args(["-u", unit, "-n", "3", "--no-pager", "-o", "cat"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    txt.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("Scheduled restart") && !l.starts_with("Stopped "))
        .map(|s| {
            if s.len() > 120 {
                let mut end = 120;
                while end > 0 && !s.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…", &s[..end])
            } else {
                s.to_string()
            }
        })
}

pub(crate) fn systemd_active(unit: &str) -> Option<String> {
    let out = Command::new("systemctl")
        .args(["is-active", unit])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if txt.is_empty() { None } else { Some(txt) }
}

static BIN_CACHE: OnceLock<RwLock<HashMap<String, PathBuf>>> = OnceLock::new();

pub(crate) fn resolve_binary(bin: &str) -> Option<PathBuf> {
    let cache = BIN_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read()
        && let Some(hit) = guard.get(bin)
        && hit.is_file()
    {
        return Some(hit.clone());
    }

    let path_env = std::env::var_os("PATH");
    let found = path_env
        .as_deref()
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(
            ["/usr/sbin", "/sbin", "/usr/bin", "/usr/local/sbin", "/usr/local/bin"]
                .into_iter()
                .map(PathBuf::from),
        )
        .map(|dir| dir.join(bin))
        .find(|p| p.is_file());

    if let Some(ref path) = found
        && let Ok(mut guard) = cache.write()
    {
        guard.insert(bin.to_string(), path.clone());
    }
    found
}

pub(crate) fn binary_exists(bin: &str) -> bool {
    resolve_binary(bin).is_some()
}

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

fn probe_host_services(kvm_available: bool) -> Vec<HostServiceInfo> {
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

    // Optional binary-only add-ons across Compute/Media, Networking, Storage, and Monitoring
    const OPTIONAL_BINS: &[(&str, &str, &[&str], &str)] = &[
        ("ffmpeg", "FFmpeg Media Transcoder", &["ffmpeg"], "ffmpeg ready"),
        ("nftables", "nftables Firewall", &["nft"], "nft ready"),
        ("wireguard", "WireGuard VPN Tools", &["wg"], "wg + qrencode ready"),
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
        ("caddy", "caddy", "Caddy HTTPS Proxy", "caddy", false),
        ("authelia", "authelia", "Authelia OIDC", "authelia", false),
        ("lldap", "lldap", "LLDAP Directory", "lldap", false),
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
pub(crate) fn missing_installable_components() -> Vec<String> {
    probe_host_services(Path::new("/dev/kvm").exists())
        .into_iter()
        .filter(|s| {
            s.installable && (s.state == "missing" || (s.name == "cloud-hypervisor" && s.state == "inactive"))
        })
        .map(|s| s.name)
        .collect()
}


pub fn probe_host_interfaces() -> Vec<HostInterfaceInfo> {
    let mut stats: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    if let Ok(raw) = fs::read_to_string("/proc/net/dev") {
        for line in raw.lines().skip(2) {
            if let Some((iface, rest)) = line.split_once(':') {
                let cols: Vec<u64> = rest
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
                if cols.len() >= 9 {
                    stats.insert(iface.trim().to_string(), (cols[0], cols[8]));
                }
            }
        }
    }

    let mut ipv4_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Ok(out) = Command::new("ip")
        .args(["-j", "-4", "addr", "show"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(arr) = val.as_array()
    {
        for entry in arr {
            let Some(name) = entry.get("ifname").and_then(|v| v.as_str()) else {
                continue;
            };
            let mut addrs = Vec::new();
            if let Some(infos) = entry.get("addr_info").and_then(|v| v.as_array()) {
                for ai in infos {
                    if let (Some(local), Some(prefix)) = (
                        ai.get("local").and_then(|v| v.as_str()),
                        ai.get("prefixlen").and_then(|v| v.as_u64()),
                    ) {
                        addrs.push(format!("{local}/{prefix}"));
                    }
                }
            }
            ipv4_map.insert(name.to_string(), addrs);
        }
    }

    let mut result = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return result;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();

    for name in names {
        let base = Path::new("/sys/class/net").join(&name);
        let state = fs::read_to_string(base.join("operstate"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".into());
        let mac = fs::read_to_string(base.join("address"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let is_bridge = base.join("bridge").exists();
        let (rx_bytes, tx_bytes) = stats.get(&name).copied().unwrap_or((0, 0));
        let ipv4 = ipv4_map.remove(&name).unwrap_or_default();
        result.push(HostInterfaceInfo {
            name,
            state,
            mac,
            ipv4,
            rx_bytes,
            tx_bytes,
            is_bridge,
        });
    }
    result
}

pub fn probe_storage_pools() -> Vec<StoragePoolInfo> {
    let mut pools = Vec::new();
    let Ok(out) = Command::new("df")
        .args(["-B1", "-P", "-T"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return pools;
    };
    if !out.status.success() {
        return pools;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut seen_mounts = std::collections::BTreeSet::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 7 {
            continue;
        }
        let fs_name = cols[0];
        let fstype = cols[1];
        if matches!(
            fstype,
            "tmpfs" | "devtmpfs" | "squashfs" | "overlay" | "efivarfs" | "proc" | "sysfs" | "cgroup2"
        ) {
            continue;
        }
        let total: u64 = cols[2].parse().unwrap_or(0);
        let used: u64 = cols[3].parse().unwrap_or(0);
        let avail: u64 = cols[4].parse().unwrap_or(0);
        let mountpoint = cols[6..].join(" ");
        if total == 0 || !seen_mounts.insert(mountpoint.clone()) {
            continue;
        }
        let used_pct = ((used as f64 / total as f64) * 100.0) as f32;
        pools.push(StoragePoolInfo {
            name: fs_name.to_string(),
            mountpoint,
            fstype: fstype.to_string(),
            total_bytes: total,
            used_bytes: used,
            avail_bytes: avail,
            used_pct,
        });
    }
    pools
}

/* -------------------------------------------------------------------------- */
/* Live Background Task & Event Hub (SSE)                                     */
/* -------------------------------------------------------------------------- */

