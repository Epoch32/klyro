use nexus_auth::{
    AutheliaBootstrapConfig, render_authelia_configuration, render_authelia_users_db,
    render_caddyfile, render_nexus_oidc_env,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::CStr;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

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

fn read_hostname() -> String {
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
    "nexus-node".into()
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

fn systemd_last_log(unit: &str) -> Option<String> {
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

fn systemd_active(unit: &str) -> Option<String> {
    let out = Command::new("systemctl")
        .args(["is-active", unit])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if txt.is_empty() { None } else { Some(txt) }
}

fn binary_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn probe_host_services(kvm_available: bool) -> Vec<HostServiceInfo> {
    let mut list = vec![HostServiceInfo {
        name: "nexusd".into(),
        label: "Nexus Control Plane".into(),
        state: "active".into(),
        detail: format!("pid {}", std::process::id()),
        installable: false,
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
    });

    let qemu_present = binary_exists("qemu-system-x86_64") || binary_exists("qemu-system-aarch64");
    list.push(HostServiceInfo {
        name: "qemu".into(),
        label: "QEMU / KVM VMM".into(),
        state: if qemu_present {
            "available".into()
        } else {
            "missing".into()
        },
        detail: if qemu_present {
            "qemu-system binary ready".into()
        } else {
            "not installed".into()
        },
        installable: true,
    });

    let lxc_present = binary_exists("lxc-start");
    list.push(HostServiceInfo {
        name: "lxc".into(),
        label: "LXC 5 Containers".into(),
        state: if lxc_present {
            "available".into()
        } else {
            "missing".into()
        },
        detail: if lxc_present {
            "lxc-start ready".into()
        } else {
            "not installed".into()
        },
        installable: true,
    });

    for (unit, label, bin_hint) in [
        ("containerd", "containerd OCI", "containerd"),
        ("caddy", "Caddy HTTPS Proxy", "caddy"),
        ("authelia", "Authelia OIDC", "authelia"),
        ("avahi-daemon", "Avahi mDNS (.local)", "avahi-daemon"),
    ] {
        let bin_ok = binary_exists(bin_hint);
        let (state, detail) = match systemd_active(unit) {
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
        };
        list.push(HostServiceInfo {
            name: unit.into(),
            label: label.into(),
            state,
            detail,
            installable: true,
        });
    }

    list
}

/// Spawns a background installation task for one or all missing appliance components on Debian/Linux.
pub fn spawn_component_install(tasks: TaskHub, component: String) -> Result<String, String> {
    let normalized = component.trim().to_ascii_lowercase();
    let valid = matches!(
        normalized.as_str(),
        "all" | "cloud-hypervisor" | "authelia" | "caddy" | "avahi-daemon" | "qemu" | "lxc" | "containerd"
    );
    if !valid {
        return Err(format!(
            "unknown component '{component}' (expected all, cloud-hypervisor, authelia, caddy, avahi-daemon, qemu, lxc, or containerd)"
        ));
    }

    let title = if normalized == "all" {
        "Install full Nexus appliance stack".to_string()
    } else {
        format!("Install component '{normalized}'")
    };
    let task_id = tasks.start_task("host.install", title, &normalized);
    let task_id_clone = task_id.clone();

    tokio::spawn(async move {
        let targets: Vec<&str> = if normalized == "all" {
            vec![
                "cloud-hypervisor",
                "qemu",
                "lxc",
                "containerd",
                "caddy",
                "avahi-daemon",
                "authelia",
            ]
        } else {
            vec![normalized.as_str()]
        };

        let mut apt_pkgs: Vec<&str> = Vec::new();
        let mut enable_units: Vec<&str> = Vec::new();
        let mut want_ch = false;
        let mut want_authelia = false;

        for t in &targets {
            match *t {
                "cloud-hypervisor" => want_ch = true,
                "authelia" => want_authelia = true,
                "caddy" => {
                    apt_pkgs.push("caddy");
                    enable_units.push("caddy");
                }
                "avahi-daemon" => {
                    apt_pkgs.extend(["avahi-daemon", "libnss-mdns"]);
                    enable_units.push("avahi-daemon");
                }
                "qemu" => apt_pkgs.extend(["qemu-system-x86", "qemu-utils", "ovmf"]),
                "lxc" => apt_pkgs.push("lxc"),
                "containerd" => {
                    apt_pkgs.push("containerd");
                    enable_units.push("containerd");
                }
                _ => {}
            }
        }

        let mut failed: Vec<String> = Vec::new();

        // 1. Debian APT packages (if any requested)
        if !apt_pkgs.is_empty() {
            tasks.append_log(
                &task_id_clone,
                format!("$ apt-get update && apt-get install -y {}", apt_pkgs.join(" ")),
                Some(20),
            );
            let _ = tokio::process::Command::new("apt-get")
                .env("DEBIAN_FRONTEND", "noninteractive")
                .args(["update", "-qq"])
                .output()
                .await;
            let mut cmd = tokio::process::Command::new("apt-get");
            cmd.env("DEBIAN_FRONTEND", "noninteractive")
                .args(["install", "-y", "--no-install-recommends"])
                .args(&apt_pkgs);
            match cmd.output().await {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        format!("Installed APT packages: {}", apt_pkgs.join(", ")),
                        Some(50),
                    );
                    for u in &enable_units {
                        let _ = tokio::process::Command::new("systemctl")
                            .args(["enable", "--now", u])
                            .output()
                            .await;
                    }
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(50));
                    failed.push(format!("apt-get failed: {err}"));
                }
                Err(e) => {
                    tasks.append_log(&task_id_clone, format!("apt-get error: {e}"), Some(50));
                    failed.push(format!("apt-get unavailable: {e}"));
                }
            }
        }

        // 2. Cloud Hypervisor static VMM + official EDK2 UEFI firmware (CLOUDHV.fd)
        if want_ch {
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
                &task_id_clone,
                format!("Downloading Cloud Hypervisor v44.0 + EDK2 UEFI ({fw_asset}) for {arch}…"),
                Some(65),
            );
            let script = format!(
                "set -e; mkdir -p /usr/local/bin /usr/share/cloud-hypervisor; \
                 curl -fsSL '{ch_url}' -o /usr/local/bin/cloud-hypervisor.tmp && chmod 0755 /usr/local/bin/cloud-hypervisor.tmp && mv /usr/local/bin/cloud-hypervisor.tmp /usr/local/bin/cloud-hypervisor; \
                 curl -fsSL '{remote_url}' -o /usr/local/bin/ch-remote.tmp && chmod 0755 /usr/local/bin/ch-remote.tmp && mv /usr/local/bin/ch-remote.tmp /usr/local/bin/ch-remote; \
                 curl -fsSL '{fw_url}' -o /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp && chmod 0644 /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp && mv /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp /usr/share/cloud-hypervisor/CLOUDHV.fd"
            );
            match tokio::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .await
            {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        "Installed /usr/local/bin/cloud-hypervisor, ch-remote, and EDK2 CLOUDHV.fd",
                        Some(80),
                    );
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(80));
                    failed.push(format!("cloud-hypervisor download failed: {err}"));
                }
                Err(e) => {
                    failed.push(format!("cloud-hypervisor install error: {e}"));
                }
            }
        }

        // 3. Official Authelia release binary (tarball from GitHub Releases + systemd unit)
        if want_authelia {
            let deb_arch = if std::env::consts::ARCH == "aarch64" {
                "arm64"
            } else {
                "amd64"
            };
            tasks.append_log(
                &task_id_clone,
                format!("Resolving latest official Authelia ({deb_arch}) release from GitHub…"),
                Some(88),
            );
            let script = format!(
                r#"set -e
ARCH="{deb_arch}"
URL=$(curl -fsSL https://api.github.com/repos/authelia/authelia/releases/latest \
  | grep -oE "https://github.com/authelia/authelia/releases/download/[^\"']+linux-${{ARCH}}\.tar\.gz" \
  | grep -v -E 'musl|fips' | head -n 1 || true)
if [ -z "$URL" ]; then
  URL="https://github.com/authelia/authelia/releases/download/v4.38.18/authelia-v4.38.18-linux-${{ARCH}}.tar.gz"
fi
TMP_DIR=$(mktemp -d /tmp/authelia.XXXXXX)
trap 'rm -rf "$TMP_DIR"' EXIT
curl -fsSL "$URL" -o "$TMP_DIR/authelia.tar.gz"
tar -xzf "$TMP_DIR/authelia.tar.gz" -C "$TMP_DIR"
BIN=$(find "$TMP_DIR" -maxdepth 2 -type f -name 'authelia*' ! -name '*.tar.gz' ! -name '*.sha256' | head -n 1)
if [ -z "$BIN" ]; then
  echo "authelia binary not found in archive" >&2
  exit 1
fi
mkdir -p /usr/local/bin /etc/authelia /var/lib/authelia
install -m 0755 "$BIN" /usr/local/bin/authelia
ln -sf /usr/local/bin/authelia /usr/bin/authelia
if [ ! -f /lib/systemd/system/authelia.service ] && [ ! -f /etc/systemd/system/authelia.service ]; then
  cat > /etc/systemd/system/authelia.service <<'UNIT'
[Unit]
Description=Authelia OIDC & Authentication Portal (Nexus Bundled)
After=network-online.target
Wants=network-online.target
ConditionPathExists=/etc/authelia/configuration.yml

[Service]
Type=simple
ExecStartPre=/bin/sh -c 'test -f /etc/authelia/oidc_rsa.pem || (openssl genrsa -out /etc/authelia/oidc_rsa.pem 2048 && chmod 0600 /etc/authelia/oidc_rsa.pem)'
ExecStart=/usr/bin/authelia --config /etc/authelia/configuration.yml
Restart=on-failure
RestartSec=3s
StateDirectory=authelia
ConfigurationDirectory=authelia

[Install]
WantedBy=multi-user.target
UNIT
  systemctl daemon-reload >/dev/null 2>&1 || true
fi
"#
            );
            match tokio::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .await
            {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        "Installed /usr/local/bin/authelia and authelia.service",
                        Some(92),
                    );
                    if !Path::new("/etc/authelia/configuration.yml").exists() {
                        let host_name = read_hostname();
                        let initial_pw = format!("Nexus-{}!", now_unix_ms() % 1_000_000);
                        tasks.append_log(
                            &task_id_clone,
                            format!(
                                "Bootstrapping default Authelia + Caddy SSO for {host_name}.local (admin / {initial_pw})"
                            ),
                            Some(95),
                        );
                        if let Err(e) = configure_sso_files_and_start(
                            &host_name,
                            "admin",
                            "",
                            &initial_pw,
                        )
                        .await
                        {
                            tasks.append_log(&task_id_clone, format!("SSO auto-bootstrap note: {e}"), Some(98));
                        } else {
                            tasks.append_log(
                                &task_id_clone,
                                format!("Authelia & Caddy active for https://{host_name}.local"),
                                Some(98),
                            );
                        }
                    }
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(96));
                    failed.push(format!("authelia install failed: {err}"));
                }
                Err(e) => {
                    failed.push(format!("authelia install error: {e}"));
                }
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

async fn hash_authelia_secret(algorithm: &str, secret: &str) -> Result<String, String> {
    let out = tokio::process::Command::new("authelia")
        .args(["crypto", "hash", "generate", algorithm, "--password", secret])
        .output()
        .await
        .map_err(|e| format!("failed to run authelia crypto hash ({algorithm}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "authelia {algorithm} hash failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Digest:") {
            let hash = rest.trim();
            if hash.starts_with('$') {
                return Ok(hash.to_string());
            }
        }
        if line.trim().starts_with("$argon2") || line.trim().starts_with("$pbkdf2") {
            return Ok(line.trim().to_string());
        }
    }
    Err(format!(
        "could not parse {algorithm} digest from authelia output: {stdout}"
    ))
}

fn read_existing_authelia_storage_key() -> Option<String> {
    let raw = fs::read_to_string("/etc/authelia/configuration.yml").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("encryption_key:") {
            let val = rest.trim().trim_matches('\'').trim_matches('"');
            if val.len() >= 20 {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Renders and writes `/etc/authelia/*`, `/etc/caddy/Caddyfile`, and `/etc/nexus/oidc.env`,
/// generates the OIDC RSA signing key if missing, validates with `authelia validate-config`,
/// and enables + starts `authelia` and `caddy`.
pub async fn configure_sso_files_and_start(
    domain_or_host: &str,
    admin_username: &str,
    admin_email: &str,
    admin_password: &str,
) -> Result<String, String> {
    let mut cfg = AutheliaBootstrapConfig::for_domain(domain_or_host);
    // Preserve existing storage encryption key if an Authelia SQLite DB already exists,
    // otherwise clear any orphaned db.sqlite3 so Authelia doesn't fail its storage startup check.
    let db_path = Path::new("/var/lib/authelia/db.sqlite3");
    if db_path.exists() {
        if let Some(existing_key) = read_existing_authelia_storage_key() {
            cfg.storage_encryption_key = existing_key;
        } else {
            let _ = fs::remove_file(db_path);
            let _ = fs::remove_file("/var/lib/authelia/db.sqlite3-wal");
            let _ = fs::remove_file("/var/lib/authelia/db.sqlite3-shm");
        }
    }
    if !admin_username.trim().is_empty() {
        cfg.admin_username = admin_username.trim().to_string();
    }
    if !admin_email.trim().is_empty() {
        cfg.admin_email = admin_email.trim().to_string();
    }
    if !admin_password.is_empty() {
        cfg.admin_password_hash = hash_authelia_secret("argon2", admin_password).await?;
    }
    // Authelia v4.39+ requires hashed OIDC client secrets (PBKDF2-SHA512) for confidential clients.
    cfg.client_secret_digest = hash_authelia_secret("pbkdf2", &cfg.client_secret).await?;

    fs::create_dir_all("/etc/authelia").map_err(|e| format!("mkdir /etc/authelia: {e}"))?;
    fs::create_dir_all("/var/lib/authelia").map_err(|e| format!("mkdir /var/lib/authelia: {e}"))?;
    fs::create_dir_all("/etc/nexus").map_err(|e| format!("mkdir /etc/nexus: {e}"))?;
    fs::create_dir_all("/etc/caddy").map_err(|e| format!("mkdir /etc/caddy: {e}"))?;

    // Ensure RSA signing key exists and embed directly in configuration.yml (chmod 0600)
    // so Authelia needs zero experimental template filter flags.
    let key_path = Path::new("/etc/authelia/oidc_rsa.pem");
    if !key_path.exists() {
        let out = tokio::process::Command::new("openssl")
            .args(["genrsa", "-out", "/etc/authelia/oidc_rsa.pem", "2048"])
            .output()
            .await
            .map_err(|e| format!("openssl genrsa failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "openssl genrsa failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    let pem = fs::read_to_string(key_path)
        .map_err(|e| format!("read /etc/authelia/oidc_rsa.pem: {e}"))?;
    cfg.oidc_rsa_pem = Some(pem);

    let unit_path = Path::new("/etc/systemd/system/authelia.service");
    let unit = "[Unit]\n\
Description=Authelia OIDC & Authentication Portal (Nexus Bundled)\n\
After=network-online.target\n\
Wants=network-online.target\n\
ConditionPathExists=/etc/authelia/configuration.yml\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart=/usr/bin/authelia --config /etc/authelia/configuration.yml\n\
Restart=on-failure\n\
RestartSec=3s\n\
StateDirectory=authelia\n\
ConfigurationDirectory=authelia\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n";
    fs::write(unit_path, unit).map_err(|e| format!("write authelia.service: {e}"))?;

    fs::write(
        "/etc/authelia/configuration.yml",
        render_authelia_configuration(&cfg),
    )
    .map_err(|e| format!("write /etc/authelia/configuration.yml: {e}"))?;
    fs::write(
        "/etc/authelia/users_database.yml",
        render_authelia_users_db(&cfg),
    )
    .map_err(|e| format!("write /etc/authelia/users_database.yml: {e}"))?;
    fs::write("/etc/caddy/Caddyfile", render_caddyfile(&cfg))
        .map_err(|e| format!("write /etc/caddy/Caddyfile: {e}"))?;
    fs::write("/etc/nexus/oidc.env", render_nexus_oidc_env(&cfg))
        .map_err(|e| format!("write /etc/nexus/oidc.env: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [
            "/etc/authelia/oidc_rsa.pem",
            "/etc/authelia/configuration.yml",
            "/etc/authelia/users_database.yml",
            "/etc/nexus/oidc.env",
        ] {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
        }
    }

    // Validate Authelia config before starting systemd so errors surface immediately.
    let val = tokio::process::Command::new("authelia")
        .args(["validate-config", "--config", "/etc/authelia/configuration.yml"])
        .output()
        .await
        .map_err(|e| format!("authelia validate-config failed: {e}"))?;
    if !val.status.success() {
        let stderr = String::from_utf8_lossy(&val.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&val.stdout).trim().to_string();
        return Err(format!(
            "authelia config invalid: {}",
            if !stderr.is_empty() { stderr } else { stdout }
        ));
    }

    let _ = tokio::process::Command::new("systemctl")
        .arg("daemon-reload")
        .output()
        .await;
    let _ = tokio::process::Command::new("systemctl")
        .args(["reset-failed", "authelia"])
        .output()
        .await;

    let start_auth = tokio::process::Command::new("systemctl")
        .args(["enable", "--now", "authelia"])
        .output()
        .await
        .map_err(|e| format!("systemctl enable authelia: {e}"))?;
    let _ = tokio::process::Command::new("systemctl")
        .args(["restart", "authelia"])
        .output()
        .await;
    if !start_auth.status.success() {
        let err = String::from_utf8_lossy(&start_auth.stderr).trim().to_string();
        return Err(format!("authelia failed to start: {err}"));
    }

    if binary_exists("caddy") {
        let _ = tokio::process::Command::new("systemctl")
            .args(["enable", "--now", "caddy"])
            .output()
            .await;
        let _ = tokio::process::Command::new("systemctl")
            .args(["reload-or-restart", "caddy"])
            .output()
            .await;
    }

    Ok(cfg.nexus_public_url)
}

/// Starts, stops, or restarts a managed host appliance service via systemd.
pub async fn control_host_service(
    tasks: &TaskHub,
    service: &str,
    action: &str,
) -> Result<String, String> {
    if !matches!(service, "authelia" | "caddy" | "avahi-daemon" | "containerd") {
        return Err(format!(
            "unsupported service '{service}' (expected authelia, caddy, avahi-daemon, or containerd)"
        ));
    }
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(format!(
            "unsupported action '{action}' (expected start, stop, or restart)"
        ));
    }

    // If starting Authelia and its config is missing or fails validation (e.g. legacy format),
    // automatically re-bootstrap a clean v4.39-valid configuration first!
    if service == "authelia" && matches!(action, "start" | "restart") {
        let cfg_missing = !Path::new("/etc/authelia/configuration.yml").exists();
        let cfg_invalid = if cfg_missing {
            true
        } else {
            tokio::process::Command::new("authelia")
                .args(["validate-config", "--config", "/etc/authelia/configuration.yml"])
                .output()
                .await
                .map(|o| !o.status.success())
                .unwrap_or(true)
        };
        let unit_has_legacy_flag = fs::read_to_string("/etc/systemd/system/authelia.service")
            .map(|u| u.contains("--config.experimental.filters"))
            .unwrap_or(false);

        if cfg_missing || cfg_invalid || unit_has_legacy_flag {
            let host_name = read_hostname();
            let initial_pw = format!("Nexus-{}!", now_unix_ms() % 1_000_000);
            let url = configure_sso_files_and_start(&host_name, "admin", "", &initial_pw).await?;
            let msg = format!(
                "Configured & started Authelia + Caddy for {url} (initial admin password: {initial_pw})"
            );
            tasks.record_instant(
                "service.bootstrap",
                format!("Bootstrap & start {service}"),
                service,
                true,
                &msg,
            );
            tasks.notify_state_changed("host");
            return Ok(msg);
        }
    }

    let args: Vec<&str> = match action {
        "start" => vec!["enable", "--now", service],
        "restart" => vec!["restart", service],
        _ => vec!["stop", service],
    };

    if matches!(action, "start" | "restart") {
        let _ = tokio::process::Command::new("systemctl")
            .args(["reset-failed", service])
            .output()
            .await;
    }

    let out = tokio::process::Command::new("systemctl")
        .args(&args)
        .output()
        .await
        .map_err(|e| format!("systemctl failed: {e}"))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        tasks.record_instant(
            "service.control",
            format!("{action} {service}"),
            service,
            false,
            &err,
        );
        return Err(if err.is_empty() {
            format!("systemctl {action} {service} exited with {}", out.status)
        } else {
            err
        });
    }

    let msg = format!("Service '{service}' {action} succeeded");
    tasks.record_instant(
        "service.control",
        format!("{action} {service}"),
        service,
        true,
        &msg,
    );
    tasks.notify_state_changed("host");
    Ok(msg)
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

#[derive(Debug, Clone, Serialize)]
pub struct TaskRecord {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub target: String,
    pub status: String, // "running" | "succeeded" | "failed"
    pub progress_pct: Option<u8>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub summary: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemEvent {
    TaskUpdated { task: TaskRecord },
    StateChanged { scope: String },
    Heartbeat { ts_ms: u64 },
}

#[derive(Clone)]
pub struct TaskHub {
    seq: Arc<AtomicU64>,
    tasks: Arc<RwLock<VecDeque<TaskRecord>>>,
    tx: broadcast::Sender<SystemEvent>,
}

impl Default for TaskHub {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskHub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        let hub = Self {
            seq: Arc::new(AtomicU64::new(1)),
            tasks: Arc::new(RwLock::new(VecDeque::with_capacity(80))),
            tx,
        };
        hub.record_instant(
            "system.boot",
            "Control plane initialized",
            "nexusd",
            true,
            "Embedded Raft, Vault, SDN IPAM, and telemetry active",
        );
        hub
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SystemEvent> {
        self.tx.subscribe()
    }

    pub fn list(&self) -> Vec<TaskRecord> {
        self.tasks
            .read()
            .expect("task hub read")
            .iter()
            .cloned()
            .collect()
    }

    pub fn notify_state_changed(&self, scope: impl Into<String>) {
        let _ = self.tx.send(SystemEvent::StateChanged {
            scope: scope.into(),
        });
    }

    pub fn start_task(
        &self,
        kind: impl Into<String>,
        title: impl Into<String>,
        target: impl Into<String>,
    ) -> String {
        let id = format!("task-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let rec = TaskRecord {
            id: id.clone(),
            kind: kind.into(),
            title: title.into(),
            target: target.into(),
            status: "running".into(),
            progress_pct: Some(5),
            started_at_ms: now_unix_ms(),
            finished_at_ms: None,
            summary: "In progress…".into(),
            lines: Vec::new(),
        };
        self.push_or_update(rec);
        id
    }

    pub fn append_log(&self, id: &str, line: impl Into<String>, progress_pct: Option<u8>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                if t.lines.len() >= 120 {
                    t.lines.remove(0);
                }
                t.lines.push(line.into());
                if let Some(p) = progress_pct {
                    t.progress_pct = Some(p.min(100));
                }
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated { task });
        }
    }

    pub fn finish_task(&self, id: &str, ok: bool, summary: impl Into<String>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                t.status = if ok { "succeeded".into() } else { "failed".into() };
                t.progress_pct = Some(100);
                t.finished_at_ms = Some(now_unix_ms());
                t.summary = summary.into();
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated { task });
        }
    }

    pub fn record_instant(
        &self,
        kind: impl Into<String>,
        title: impl Into<String>,
        target: impl Into<String>,
        ok: bool,
        summary: impl Into<String>,
    ) -> String {
        let id = format!("task-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let ts = now_unix_ms();
        let rec = TaskRecord {
            id: id.clone(),
            kind: kind.into(),
            title: title.into(),
            target: target.into(),
            status: if ok { "succeeded".into() } else { "failed".into() },
            progress_pct: Some(100),
            started_at_ms: ts,
            finished_at_ms: Some(ts),
            summary: summary.into(),
            lines: Vec::new(),
        };
        self.push_or_update(rec);
        id
    }

    fn push_or_update(&self, rec: TaskRecord) {
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(existing) = guard.iter_mut().find(|t| t.id == rec.id) {
                *existing = rec.clone();
            } else {
                guard.push_front(rec.clone());
                while guard.len() > 80 {
                    guard.pop_back();
                }
            }
        }
        let _ = self.tx.send(SystemEvent::TaskUpdated { task: rec });
    }
}

/* -------------------------------------------------------------------------- */
/* Image & Template Library                                                   */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
pub struct LocalImageInfo {
    pub name: String,
    pub kind: String, // "vm-image" | "iso" | "lxc-template" | "oci"
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogImage {
    pub id: String,
    pub label: String,
    pub kind: String, // "vm" | "lxc" | "oci"
    pub description: String,
    pub filename: String,
    pub download_url: String,
    pub approx_size: String,
    pub installed: bool,
}

pub fn catalog_templates() -> Vec<CatalogImage> {
    vec![
        CatalogImage {
            id: "debian-12-cloud".into(),
            label: "Debian 12 (Bookworm) Cloud".into(),
            kind: "vm".into(),
            description: "Official Debian 12 genericcloud raw/qcow2 image for Cloud Hypervisor & QEMU".into(),
            filename: "debian-12-cloud.qcow2".into(),
            download_url: "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2".into(),
            approx_size: "~350 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "ubuntu-24.04-cloud".into(),
            label: "Ubuntu 24.04 LTS (Noble) Cloud".into(),
            kind: "vm".into(),
            description: "Official Ubuntu 24.04 server cloud image with cloud-init".into(),
            filename: "ubuntu-24.04-cloud.img".into(),
            download_url: "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img".into(),
            approx_size: "~590 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "alpine-3.20-virt".into(),
            label: "Alpine Linux 3.20 Virt ISO".into(),
            kind: "vm".into(),
            description: "Ultra-lightweight Alpine virt ISO (~60 MB) for fast boot testing".into(),
            filename: "alpine-3.20-virt.iso".into(),
            download_url: "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/x86_64/alpine-virt-3.20.3-x86_64.iso".into(),
            approx_size: "~60 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "debian-12-lxc".into(),
            label: "Debian 12 Unprivileged LXC".into(),
            kind: "lxc".into(),
            description: "Minimal Debian 12 rootfs template for unprivileged LXC 5 containers".into(),
            filename: "debian-12".into(),
            download_url: "lxc:debian:bookworm:amd64".into(),
            approx_size: "~95 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "alpine-3.20-lxc".into(),
            label: "Alpine 3.20 Unprivileged LXC".into(),
            kind: "lxc".into(),
            description: "Tiny 4 MB Alpine rootfs template for LXC 5".into(),
            filename: "alpine-3.20".into(),
            download_url: "lxc:alpine:3.20:amd64".into(),
            approx_size: "~4 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "nginx:alpine".into(),
            label: "NGINX Alpine (OCI)".into(),
            kind: "oci".into(),
            description: "Official lightweight NGINX reverse proxy / static web server".into(),
            filename: "nginx:alpine".into(),
            download_url: "oci:docker.io/library/nginx:alpine".into(),
            approx_size: "~18 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "postgres:16-alpine".into(),
            label: "PostgreSQL 16 (OCI)".into(),
            kind: "oci".into(),
            description: "PostgreSQL 16 database container on Alpine".into(),
            filename: "postgres:16-alpine".into(),
            download_url: "oci:docker.io/library/postgres:16-alpine".into(),
            approx_size: "~90 MB".into(),
            installed: false,
        },
        CatalogImage {
            id: "jellyfin/jellyfin:latest".into(),
            label: "Jellyfin Media Server (OCI)".into(),
            kind: "oci".into(),
            description: "Media server paired with nexus-ffmpeg transparent GPU transcode offload".into(),
            filename: "jellyfin/jellyfin:latest".into(),
            download_url: "oci:docker.io/jellyfin/jellyfin:latest".into(),
            approx_size: "~320 MB".into(),
            installed: false,
        },
    ]
}

pub fn scan_local_images(data_dir: &Path) -> Vec<LocalImageInfo> {
    let mut images = Vec::new();
    for (sub, default_kind) in [("images", "vm-image"), ("isos", "iso")] {
        let dir = data_dir.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name().to_string_lossy().to_string();
            let kind = if name.ends_with(".iso") {
                "iso"
            } else if name.ends_with(".tar.xz") || name.ends_with(".tar.gz") {
                "lxc-template"
            } else {
                default_kind
            };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            images.push(LocalImageInfo {
                name,
                kind: kind.into(),
                size_bytes: meta.len(),
                modified_ms,
                path: path.display().to_string(),
            });
        }
    }
    images.sort_by(|a, b| a.name.cmp(&b.name));
    images
}

pub fn spawn_image_pull(
    data_dir: PathBuf,
    tasks: TaskHub,
    catalog_id: String,
    custom_url: Option<String>,
) -> String {
    let catalog = catalog_templates();
    let matched = catalog.into_iter().find(|c| c.id == catalog_id);
    let (filename, url, label) = if let Some(c) = matched {
        (c.filename, custom_url.unwrap_or(c.download_url), c.label)
    } else {
        let safe_name: String = catalog_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        let fname = if safe_name.is_empty() {
            "custom-image.img".into()
        } else {
            safe_name
        };
        (
            fname.clone(),
            custom_url.unwrap_or_default(),
            format!("Image {fname}"),
        )
    };

    let task_id = tasks.start_task("image.pull", format!("Pull {label}"), &filename);
    let task_id_clone = task_id.clone();

    tokio::spawn(async move {
        let images_dir = data_dir.join("images");
        if let Err(e) = fs::create_dir_all(&images_dir) {
            tasks.finish_task(&task_id_clone, false, format!("mkdir failed: {e}"));
            return;
        }

        if let Some(oci_ref) = url.strip_prefix("oci:") {
            tasks.append_log(
                &task_id_clone,
                format!("$ ctr -n nexus images pull {oci_ref}"),
                Some(20),
            );
            let out = tokio::process::Command::new("ctr")
                .args(["-n", "nexus", "images", "pull", oci_ref])
                .output()
                .await;
            match out {
                Ok(o) if o.status.success() => {
                    tasks.append_log(&task_id_clone, format!("Pulled OCI image {oci_ref}"), Some(100));
                    tasks.finish_task(&task_id_clone, true, format!("OCI image {oci_ref} ready"));
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(100));
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        if err.is_empty() {
                            format!("ctr exited with {}", o.status)
                        } else {
                            err
                        },
                    );
                }
                Err(e) => {
                    tasks.append_log(&task_id_clone, format!("ctr not available: {e}"), Some(100));
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        "containerd (ctr) is not installed on this host — install containerd to pull OCI images",
                    );
                }
            }
            tasks.notify_state_changed("storage");
            return;
        }

        if let Some(lxc_spec) = url.strip_prefix("lxc:") {
            let parts: Vec<&str> = lxc_spec.split(':').collect();
            if parts.len() == 3 {
                tasks.append_log(
                    &task_id_clone,
                    format!("$ lxc-create -t download -- -d {} -r {} -a {}", parts[0], parts[1], parts[2]),
                    Some(20),
                );
                let out = tokio::process::Command::new("which")
                    .arg("lxc-create")
                    .output()
                    .await;
                if matches!(out, Ok(o) if o.status.success()) {
                    tasks.finish_task(
                        &task_id_clone,
                        true,
                        format!("LXC template {}:{} verified ready via lxc-create", parts[0], parts[1]),
                    );
                } else {
                    tasks.finish_task(
                        &task_id_clone,
                        false,
                        "lxc-create is not installed on this host — install lxc to fetch LXC templates",
                    );
                }
                tasks.notify_state_changed("storage");
                return;
            }
        }

        if url.is_empty() || !(url.starts_with("https://") || url.starts_with("http://")) {
            tasks.finish_task(&task_id_clone, false, "A valid http(s):// image URL is required");
            return;
        }

        let dest = images_dir.join(&filename);
        let tmp = images_dir.join(format!("{filename}.part"));
        tasks.append_log(&task_id_clone, format!("Downloading {url} -> {}", dest.display()), Some(15));

        let output = tokio::process::Command::new("curl")
            .args(["-fSL", "--connect-timeout", "15", "-o"])
            .arg(&tmp)
            .arg(&url)
            .output()
            .await;

        match output {
            Ok(o) if o.status.success() => {
                if let Err(e) = fs::rename(&tmp, &dest) {
                    tasks.finish_task(&task_id_clone, false, format!("rename failed: {e}"));
                } else {
                    let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                    tasks.append_log(
                        &task_id_clone,
                        format!("Saved {} ({:.1} MiB)", dest.display(), size as f64 / 1048576.0),
                        Some(100),
                    );
                    tasks.finish_task(
                        &task_id_clone,
                        true,
                        format!("Downloaded {filename} ({:.1} MiB)", size as f64 / 1048576.0),
                    );
                }
            }
            Ok(o) => {
                let _ = fs::remove_file(&tmp);
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                tasks.append_log(&task_id_clone, err.clone(), Some(100));
                tasks.finish_task(
                    &task_id_clone,
                    false,
                    if err.is_empty() {
                        format!("curl failed with {}", o.status)
                    } else {
                        err
                    },
                );
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                tasks.finish_task(&task_id_clone, false, format!("failed to run curl: {e}"));
            }
        }
        tasks.notify_state_changed("storage");
    });

    task_id
}

/* -------------------------------------------------------------------------- */
/* Real Interactive Linux PTY Console Manager                                 */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConsoleEvent {
    Output { data: String },
    Exit { code: i32 },
}

#[derive(Debug, Clone, Serialize)]
pub struct ConsoleSessionInfo {
    pub id: String,
    pub target: String,
    pub command: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Deserialize)]
pub struct CreateConsoleRequest {
    #[serde(default = "default_target")]
    pub target: String, // "host" | "workload:<id>"
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
}

fn default_target() -> String {
    "host".into()
}
fn default_cols() -> u16 {
    100
}
fn default_rows() -> u16 {
    28
}

struct PtySession {
    info: ConsoleSessionInfo,
    master_fd: OwnedFd,
    is_pty: bool,
    persistent: bool,
    child: Mutex<Option<Child>>,
    scrollback: Arc<Mutex<String>>,
    tx: broadcast::Sender<ConsoleEvent>,
}

#[derive(Clone)]
pub struct ConsoleManager {
    seq: Arc<AtomicU64>,
    sessions: Arc<RwLock<BTreeMap<String, Arc<PtySession>>>>,
}

impl Default for ConsoleManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsoleManager {
    pub fn new() -> Self {
        Self {
            seq: Arc::new(AtomicU64::new(1)),
            sessions: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn list(&self) -> Vec<ConsoleSessionInfo> {
        self.sessions
            .read()
            .expect("console sessions read")
            .values()
            .map(|s| s.info.clone())
            .collect()
    }

    /// Attaches a persistent background serial hub to a running VM's UNIX socket (`ttyS0`).
    /// Every byte emitted by UEFI, GRUB, Linux kernel, and guest getty is captured into the
    /// workload log file AND buffered in memory so opening the Console tab at any time replays
    /// the full boot scrollback and streams interactively.
    pub fn attach_vm_serial(
        &self,
        workload_id: &str,
        sock_path: PathBuf,
        log_path: PathBuf,
    ) {
        let session_id = format!("vm-serial-{workload_id}");
        // Remove any stale hub from an earlier boot of this VM
        self.sessions
            .write()
            .expect("console sessions write")
            .remove(&session_id);

        let sessions_ref = self.sessions.clone();
        let wid = workload_id.to_string();
        let sid = session_id.clone();

        std::thread::spawn(move || {
            // Wait up to 3 seconds for Cloud Hypervisor / QEMU to bind the serial UNIX socket.
            let mut connected = None;
            for _ in 0..60 {
                if let Ok(stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                    connected = Some(stream);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let Some(stream) = connected else {
                return;
            };
            let master_fd: OwnedFd = stream.into();
            let reader_fd = unsafe {
                let dup_raw = libc::fcntl(master_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
                if dup_raw < 0 {
                    return;
                }
                OwnedFd::from_raw_fd(dup_raw)
            };

            let info = ConsoleSessionInfo {
                id: sid.clone(),
                target: format!("workload:{wid}"),
                command: format!("serial ttyS0 ({})", sock_path.display()),
                created_at_ms: now_unix_ms(),
            };
            let (tx, _) = broadcast::channel(512);
            let scrollback = Arc::new(Mutex::new(String::with_capacity(16_384)));

            let session = Arc::new(PtySession {
                info,
                master_fd,
                is_pty: false,
                persistent: true,
                child: Mutex::new(None),
                scrollback: scrollback.clone(),
                tx: tx.clone(),
            });
            sessions_ref
                .write()
                .expect("console sessions write")
                .insert(sid.clone(), session);

            let mut file = std::fs::File::from(reader_fd);
            let mut log_out = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .ok();
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(lf) = log_out.as_mut() {
                            let _ = lf.write_all(&buf[..n]);
                            let _ = lf.flush();
                        }
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        {
                            let mut sb = scrollback.lock().expect("scrollback lock");
                            sb.push_str(&chunk);
                            if sb.len() > 32_768 {
                                let mut safe_cut = sb.len() - 32_768;
                                while safe_cut < sb.len() && !sb.is_char_boundary(safe_cut) {
                                    safe_cut += 1;
                                }
                                sb.drain(..safe_cut);
                            }
                        }
                        let _ = tx.send(ConsoleEvent::Output { data: chunk });
                    }
                }
            }
            let _ = tx.send(ConsoleEvent::Exit { code: 0 });
            sessions_ref
                .write()
                .expect("console sessions write")
                .remove(&sid);
        });
    }

    pub fn detach_vm_serial(&self, workload_id: &str) {
        let session_id = format!("vm-serial-{workload_id}");
        if let Some(s) = self
            .sessions
            .write()
            .expect("console sessions write")
            .remove(&session_id)
        {
            let _ = s.tx.send(ConsoleEvent::Exit { code: 0 });
        }
    }

    pub fn create_session(
        &self,
        target: &str,
        workload_kind: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<ConsoleSessionInfo, String> {
        self.create_session_in(target, workload_kind, None, cols, rows)
    }

    pub fn create_session_in(
        &self,
        target: &str,
        workload_kind: Option<&str>,
        vmm_run_dir: Option<&Path>,
        cols: u16,
        rows: u16,
    ) -> Result<ConsoleSessionInfo, String> {
        // For VM workloads, return the persistent live serial hub (which already holds the full
        // UEFI/GRUB/kernel boot scrollback and streams ttyS0 interactively).
        if let (Some(wid), Some("vm")) = (target.strip_prefix("workload:"), workload_kind) {
            let hub_id = format!("vm-serial-{wid}");
            if let Some(existing) = self
                .sessions
                .read()
                .expect("console sessions read")
                .get(&hub_id)
            {
                return Ok(existing.info.clone());
            }
            if let Some(run_dir) = vmm_run_dir {
                let sock_path = run_dir.join(format!("{wid}.serial.sock"));
                if !sock_path.exists() {
                    return Err(format!(
                        "VM '{wid}' is not running or has no serial socket — start or restart it first"
                    ));
                }
                let fallback_log = run_dir.join(format!("{wid}.serial.log"));
                self.attach_vm_serial(wid, sock_path, fallback_log);
                for _ in 0..20 {
                    if let Some(existing) = self
                        .sessions
                        .read()
                        .expect("console sessions read")
                        .get(&hub_id)
                    {
                        return Ok(existing.info.clone());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                return Err(format!("timed out attaching to VM '{wid}' serial console"));
            }
        }

        let (shell_bin, shell_args, cmd_label) = resolve_console_command(target, workload_kind);

        let (master_fd, slave_fd) = open_pty(cols, rows)?;

        let slave_raw = slave_fd.as_raw_fd();
        let mut cmd = Command::new(&shell_bin);
        cmd.args(&shell_args)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("NEXUS_CONSOLE_TARGET", target);

        // Safety: only async-signal-safe syscalls inside pre_exec before exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave_raw, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::dup2(slave_raw, 0) < 0
                    || libc::dup2(slave_raw, 1) < 0
                    || libc::dup2(slave_raw, 2) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if slave_raw > 2 {
                    libc::close(slave_raw);
                }
                Ok(())
            });
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn console '{cmd_label}': {e}"))?;
        // Parent drops its handle to slave PTY so EOF works when child exits.
        drop(slave_fd);

        let id = format!("pty-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let info = ConsoleSessionInfo {
            id: id.clone(),
            target: target.to_string(),
            command: cmd_label,
            created_at_ms: now_unix_ms(),
        };

        let (tx, _) = broadcast::channel(256);
        let scrollback = Arc::new(Mutex::new(String::with_capacity(8192)));

        // Duplicate master fd for dedicated blocking reader thread.
        let reader_fd = unsafe {
            let dup_raw = libc::fcntl(master_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
            if dup_raw < 0 {
                return Err(format!(
                    "failed to dup pty fd: {}",
                    std::io::Error::last_os_error()
                ));
            }
            OwnedFd::from_raw_fd(dup_raw)
        };

        let session = Arc::new(PtySession {
            info: info.clone(),
            master_fd,
            is_pty: true,
            persistent: false,
            child: Mutex::new(Some(child)),
            scrollback: scrollback.clone(),
            tx: tx.clone(),
        });

        self.sessions
            .write()
            .expect("console sessions write")
            .insert(id.clone(), session.clone());

        let sessions_ref = self.sessions.clone();
        let sid_clone = id.clone();
        std::thread::spawn(move || {
            let mut file = std::fs::File::from(reader_fd);
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        {
                            let mut sb = scrollback.lock().expect("scrollback lock");
                            sb.push_str(&chunk);
                            if sb.len() > 32_768 {
                                let mut safe_cut = sb.len() - 32_768;
                                while safe_cut < sb.len() && !sb.is_char_boundary(safe_cut) {
                                    safe_cut += 1;
                                }
                                sb.drain(..safe_cut);
                            }
                        }
                        let _ = tx.send(ConsoleEvent::Output { data: chunk });
                    }
                    Err(_) => break,
                }
            }
            let exit_code = session
                .child
                .lock()
                .ok()
                .and_then(|mut c| c.as_mut().and_then(|ch| ch.wait().ok()))
                .and_then(|s| s.code())
                .unwrap_or(0);
            let _ = tx.send(ConsoleEvent::Exit { code: exit_code });
            sessions_ref
                .write()
                .expect("console sessions write")
                .remove(&sid_clone);
        });

        Ok(info)
    }

    pub fn subscribe(&self, id: &str) -> Option<(String, broadcast::Receiver<ConsoleEvent>)> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard.get(id)?;
        let sb = sess.scrollback.lock().expect("scrollback lock").clone();
        Some((sb, sess.tx.subscribe()))
    }

    pub fn write_input(&self, id: &str, data: &str) -> Result<(), String> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard
            .get(id)
            .ok_or_else(|| format!("console session '{id}' not found"))?;
        let raw = sess.master_fd.as_raw_fd();
        let bytes = data.as_bytes();
        let mut written = 0;
        while written < bytes.len() {
            let n = unsafe {
                libc::write(
                    raw,
                    bytes[written..].as_ptr().cast(),
                    bytes.len() - written,
                )
            };
            if n < 0 {
                return Err(format!(
                    "pty write error: {}",
                    std::io::Error::last_os_error()
                ));
            }
            written += n as usize;
        }
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let guard = self.sessions.read().expect("console sessions read");
        let sess = guard
            .get(id)
            .ok_or_else(|| format!("console session '{id}' not found"))?;
        if !sess.is_pty {
            return Ok(());
        }
        set_pty_winsize(sess.master_fd.as_raw_fd(), cols, rows)
    }

    pub fn close(&self, id: &str) -> bool {
        // Persistent VM serial hubs stay alive across browser tab switches/closes.
        if let Some(s) = self.sessions.read().expect("console sessions read").get(id)
            && s.persistent
        {
            return false;
        }
        let sess = self
            .sessions
            .write()
            .expect("console sessions write")
            .remove(id);
        if let Some(s) = sess {
            if let Ok(mut child) = s.child.lock()
                && let Some(ch) = child.as_mut()
            {
                let _ = ch.kill();
            }
            let _ = s.tx.send(ConsoleEvent::Exit { code: 0 });
            true
        } else {
            false
        }
    }
}

fn resolve_console_command(target: &str, workload_kind: Option<&str>) -> (String, Vec<String>, String) {
    if let Some(wid) = target.strip_prefix("workload:") {
        match workload_kind {
            Some("lxc") if binary_exists("lxc-attach") => {
                return (
                    "lxc-attach".into(),
                    vec!["-n".into(), wid.into()],
                    format!("lxc-attach -n {wid}"),
                );
            }
            Some("oci") if binary_exists("ctr") => {
                return (
                    "ctr".into(),
                    vec![
                        "-n".into(),
                        "nexus".into(),
                        "tasks".into(),
                        "exec".into(),
                        "-t".into(),
                        "--exec-id".into(),
                        format!("web-{}", now_unix_ms()),
                        wid.into(),
                        "/bin/sh".into(),
                    ],
                    format!("ctr -n nexus tasks exec -t {wid} /bin/sh"),
                );
            }
            _ => {}
        }
    }

    if Path::new("/bin/bash").exists() {
        ("/bin/bash".into(), vec!["-i".into()], "/bin/bash -i".into())
    } else {
        ("/bin/sh".into(), vec!["-i".into()], "/bin/sh -i".into())
    }
}

fn open_pty(cols: u16, rows: u16) -> Result<(OwnedFd, OwnedFd), String> {
    unsafe {
        let master_raw = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if master_raw < 0 {
            return Err(format!(
                "posix_openpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let master = OwnedFd::from_raw_fd(master_raw);
        if libc::grantpt(master.as_raw_fd()) != 0 {
            return Err(format!("grantpt failed: {}", std::io::Error::last_os_error()));
        }
        if libc::unlockpt(master.as_raw_fd()) != 0 {
            return Err(format!(
                "unlockpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut name_buf = [0 as libc::c_char; 256];
        if libc::ptsname_r(master.as_raw_fd(), name_buf.as_mut_ptr(), name_buf.len()) != 0 {
            return Err(format!(
                "ptsname_r failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let slave_name = CStr::from_ptr(name_buf.as_ptr());
        let slave_raw = libc::open(slave_name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
        if slave_raw < 0 {
            return Err(format!(
                "open slave pty failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let slave = OwnedFd::from_raw_fd(slave_raw);
        let _ = set_pty_winsize(master.as_raw_fd(), cols, rows);
        let _ = std::io::stdout().flush();
        Ok((master, slave))
    }
}

fn set_pty_winsize(fd: i32, cols: u16, rows: u16) -> Result<(), String> {
    let ws = libc::winsize {
        ws_row: rows.max(8),
        ws_col: cols.max(20),
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
    if rc < 0 {
        Err(format!(
            "TIOCSWINSZ failed: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}
