use super::{DnsmasqManager, DnsmasqStatus, WorkloadDnsHost};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tracing::{info, warn};

impl DnsmasqManager {
    /// Writes `resolv.conf`, `hosts`, `dhcp-hosts`, and `dnsmasq.conf`, ensures `nxbr0` is up,
    /// and either sends `SIGHUP` (zero-downtime reload) or spawns/restarts `dnsmasq`.
    pub async fn sync(&self, workloads: &[WorkloadDnsHost]) -> DnsmasqStatus {
        let _guard = self.sync_lock.lock().await;
        if let Err(e) = tokio::fs::create_dir_all(&self.run_dir).await {
            self.set_error(Some(format!("create dns run dir failed: {e}")));
            return self.status_with_pid(None);
        }
        let _ = tokio::fs::create_dir_all(self.hosts_dir_path()).await;
        let _ = tokio::fs::create_dir_all(self.dhcp_hosts_dir_path()).await;

        let resolv_body = self.render_resolv_conf();
        let hosts_body = self.render_hosts(workloads);
        let dhcp_hosts_body = self.render_dhcp_hosts(workloads);
        let conf_body = self.render_conf();

        let _ = write_atomic_async(&self.resolv_conf_path(), &resolv_body).await;
        let _ = write_atomic_async(&self.hosts_path(), &hosts_body).await;
        let _ = write_atomic_async(&self.dhcp_hosts_path(), &dhcp_hosts_body).await;

        let Some(bin) = find_dnsmasq_binary() else {
            self.set_error(Some(
                "dnsmasq binary not installed (install 'dnsmasq-base' from Settings → Appliance Stack or Networking)".into(),
            ));
            return self.status_with_pid(None);
        };

        let blocklist_sig = file_sig(&self.run_dir.join("blocklist.conf")).await;
        let applied_stamp = format!("{conf_body}\n# blocklist_sig={blocklist_sig}\n");
        let applied_path = self.run_dir.join("dnsmasq.conf.applied");
        let prev_applied = tokio::fs::read_to_string(&applied_path).await.ok();
        let conf_changed = prev_applied.as_deref() != Some(applied_stamp.as_str());
        if let Err(e) = write_atomic_async(&self.conf_path(), &conf_body).await {
            self.set_error(Some(format!("failed to write dnsmasq.conf: {e}")));
            return self.status_with_pid(None);
        }

        let current_pid = self.running_pid_async().await;

        // Fast path: dnsmasq watches `hostsdir` and `dhcp-hostsdir` via Linux inotify,
        // so atomic writes above reload live records instantly without SIGHUP or restart.
        if let Some(pid) = current_pid
            && !conf_changed
        {
            self.set_error(None);
            return self.status_with_pid(Some(pid));
        }

        // Ensure the SDN bridge (`nxbr0`) and any DHCP-enabled VLAN bridges exist before starting dnsmasq.
        if let Err(e) = ensure_sdn_bridge(&self.bridge, self.gateway, self.prefix_len).await {
            self.set_error(Some(e));
            return self.status_with_pid(None);
        }
        for sub in self.extra_subnets() {
            let _ = ensure_sdn_bridge(&sub.bridge, sub.gateway, sub.prefix_len).await;
        }

        // Prefer supervising dnsmasq through its dedicated systemd unit when installed as root.
        #[cfg(target_os = "linux")]
        let use_unit = {
            use std::os::unix::fs::MetadataExt;
            let is_root = fs::metadata("/proc/self").map(|m| m.uid() == 0).unwrap_or(false);
            is_root
                && Path::new("/run/systemd/system").is_dir()
                && Command::new("systemctl")
                    .args(["cat", "klyro-dnsmasq.service"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .await
                    .map(|s| s.success())
                    .unwrap_or(false)
        };
        #[cfg(not(target_os = "linux"))]
        let use_unit = false;

        if use_unit {
            let out = Command::new("systemctl")
                .args(["restart", "klyro-dnsmasq.service"])
                .output()
                .await;
            match out {
                Ok(o) if o.status.success() => {
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    let _ = write_atomic_async(&applied_path, &applied_stamp).await;
                    let pid = self.running_pid_async().await;
                    self.set_error(None);
                    return self.status_with_pid(pid);
                }
                Ok(o) => {
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    warn!("klyro-dnsmasq.service restart failed: {msg}");
                }
                Err(e) => warn!("systemctl restart klyro-dnsmasq.service error: {e}"),
            }
        }

        // Fallback: stop any running Klyro dnsmasq instance(s) and spawn directly.
        let conf_path = self.conf_path();
        let mut to_stop = tokio::task::spawn_blocking(move || find_klyro_dnsmasq_pids(&conf_path))
            .await
            .unwrap_or_default();
        if let Some(pid) = current_pid
            && !to_stop.contains(&pid)
        {
            to_stop.push(pid);
        }
        for pid in to_stop {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            if process_is_dnsmasq_async(pid).await {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status()
                    .await;
            }
        }
        let _ = tokio::fs::remove_file(self.pid_path()).await;

        let conf_arg = format!("--conf-file={}", self.conf_path().display());
        let final_pid = match Command::new(&bin).arg(&conf_arg).output().await {
            Ok(out) if out.status.success() => {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                if let Some(pid) = self.running_pid_async().await {
                    let _ = write_atomic_async(&applied_path, &applied_stamp).await;
                    info!(
                        "Klyro SDN dnsmasq active (pid {pid}) on {}:53 (interface {})",
                        self.gateway, self.bridge
                    );
                    self.set_error(None);
                    Some(pid)
                } else {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let msg = if stderr.is_empty() {
                        "dnsmasq exited immediately after startup".into()
                    } else {
                        stderr
                    };
                    warn!("dnsmasq did not stay running: {msg}");
                    self.set_error(Some(msg));
                    None
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let msg = if stderr.is_empty() {
                    format!("dnsmasq failed with exit status {}", out.status)
                } else {
                    stderr
                };
                warn!("failed to start dnsmasq: {msg}");
                self.set_error(Some(msg));
                None
            }
            Err(e) => {
                self.set_error(Some(format!("failed to execute {}: {e}", bin.display())));
                None
            }
        };

        self.status_with_pid(final_pid)
    }

    async fn running_pid_async(&self) -> Option<u32> {
        if let Ok(raw) = tokio::fs::read_to_string(self.pid_path()).await
            && let Ok(pid) = raw.trim().parse::<u32>()
            && process_is_dnsmasq_async(pid).await
        {
            return Some(pid);
        }
        let conf_path = self.conf_path();
        tokio::task::spawn_blocking(move || find_klyro_dnsmasq_pids(&conf_path).into_iter().next())
            .await
            .ok()
            .flatten()
    }

    pub fn running_pid(&self) -> Option<u32> {
        if let Ok(raw) = fs::read_to_string(self.pid_path())
            && let Ok(pid) = raw.trim().parse::<u32>()
            && process_is_dnsmasq(pid)
        {
            return Some(pid);
        }
        find_klyro_dnsmasq_pids(&self.conf_path()).into_iter().next()
    }

    pub fn status(&self) -> DnsmasqStatus {
        let pid = self.running_pid();
        self.status_with_pid(pid)
    }

    fn status_with_pid(&self, pid: Option<u32>) -> DnsmasqStatus {
        let s = self.settings();
        let installed = find_dnsmasq_binary().is_some();
        let last_error = self.last_error.read().expect("dns error lock").clone();
        DnsmasqStatus {
            installed,
            running: pid.is_some(),
            pid,
            bridge: self.bridge.clone(),
            listen_ip: self.gateway.to_string(),
            port: 53,
            domain: s.domain.clone(),
            search_domains: self.search_domains(),
            upstream_servers: s.upstream_servers,
            dhcp_enabled: s.enable_dhcp,
            hosts_path: self.hosts_path().display().to_string(),
            resolv_conf_path: self.resolv_conf_path().display().to_string(),
            last_error,
        }
    }
}

/// Ensures the Linux SDN bridge (`nxbr0`) exists with its gateway IPv4 address, UP state,
/// IPv4 forwarding, and `nftables` NAT masquerade.
pub async fn ensure_sdn_bridge(
    bridge: &str,
    gateway: Ipv4Addr,
    prefix_len: u8,
) -> Result<(), String> {
    let subnet_mask = if prefix_len == 0 {
        0u32
    } else {
        !0u32 << (32 - prefix_len)
    };
    let subnet_net = Ipv4Addr::from(u32::from(gateway) & subnet_mask);
    let subnet_cidr = format!("{subnet_net}/{prefix_len}");
    let script = format!(
        "set -e; \
         ip link show {bridge} >/dev/null 2>&1 || (ip link add name {bridge} type bridge && ip addr add {gateway}/{prefix_len} dev {bridge} && ip link set {bridge} up); \
         ip addr show dev {bridge} | grep -q '{gateway}/' || ip addr add {gateway}/{prefix_len} dev {bridge}; \
         ip link set {bridge} up; \
         sysctl -qw net.ipv4.ip_forward=1 || true; \
         if command -v nft >/dev/null 2>&1; then \
           nft list table ip klyro_nat >/dev/null 2>&1 || (nft add table ip klyro_nat && nft 'add chain ip klyro_nat postrouting {{ type nat hook postrouting priority srcnat; policy accept; }}' && nft add rule ip klyro_nat postrouting ip saddr {subnet_cidr} oifname != \"{bridge}\" masquerade); \
         fi"
    );
    let out = Command::new("sh")
        .args(["-c", &script])
        .output()
        .await
        .map_err(|e| format!("failed to configure SDN bridge '{bridge}': {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "failed to bring up SDN bridge '{bridge}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

pub fn find_dnsmasq_binary() -> Option<PathBuf> {
    for candidate in ["/usr/sbin/dnsmasq", "/usr/bin/dnsmasq", "/sbin/dnsmasq"] {
        let p = Path::new(candidate);
        if p.exists() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let p = dir.join("dnsmasq");
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

fn find_klyro_dnsmasq_pids(conf_path: &Path) -> Vec<u32> {
    let needle = format!("--conf-file={}", conf_path.display());
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(raw) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&raw).replace('\0', " ");
        if cmdline.contains("dnsmasq") && cmdline.contains(&needle) {
            pids.push(pid);
        }
    }
    pids
}

async fn process_is_dnsmasq_async(pid: u32) -> bool {
    let comm_path = format!("/proc/{pid}/comm");
    if let Ok(comm) = tokio::fs::read_to_string(comm_path).await {
        return comm.trim() == "dnsmasq";
    }
    false
}

fn process_is_dnsmasq(pid: u32) -> bool {
    let comm_path = format!("/proc/{pid}/comm");
    if let Ok(comm) = fs::read_to_string(comm_path) {
        return comm.trim() == "dnsmasq";
    }
    false
}

async fn file_sig(path: &Path) -> String {
    let Ok(bytes) = tokio::fs::read(path).await else {
        return "missing".into();
    };
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in &bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{}:{hash:016x}", bytes.len())
}

async fn write_atomic_async(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension("part");
    tokio::fs::write(&tmp, contents).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}
