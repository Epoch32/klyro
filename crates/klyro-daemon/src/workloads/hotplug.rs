use super::{PlannedNic, WorkloadState, WorkloadSupervisor};
use klyro_core::manifest::{VmmKind, Workload};
use std::fs;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tracing::{info, warn};

impl WorkloadSupervisor {
    /// Live hot-plugs or hot-unplugs secondary SDN NICs on a running VM or LXC container
    /// without restarting the workload. Returns a human-readable summary if live NICs changed.
    pub async fn reconcile_live_extra_nics(
        &self,
        id: &str,
        old_wk: &Workload,
        new_wk: &Workload,
    ) -> Result<Option<String>, String> {
        let entry = self.refresh_entry(id);
        if entry.state != WorkloadState::Running {
            return Ok(None);
        }

        let old_plan = self.plan(id, old_wk)?;
        let new_plan = self.plan(id, new_wk)?;
        if nics_match(&old_plan.extra_nics, &new_plan.extra_nics) {
            return Ok(None);
        }

        let mut added = 0usize;
        let mut removed = 0usize;

        match new_wk {
            Workload::Vm(vm) => {
                // 1. Hot-unplug any old secondary NICs that changed slot or were removed.
                for (idx, old_nic) in old_plan.extra_nics.iter().enumerate() {
                    let nic_idx = idx + 1;
                    let same_slot = new_plan
                        .extra_nics
                        .get(idx)
                        .map(|n| n.network == old_nic.network)
                        .unwrap_or(false);
                    if !same_slot {
                        self.hotunplug_vm_nic(id, vm.vmm, nic_idx, old_nic).await?;
                        removed += 1;
                    }
                }
                // 2. Hot-plug any newly attached or re-slotted secondary NICs.
                for (idx, new_nic) in new_plan.extra_nics.iter().enumerate() {
                    let nic_idx = idx + 1;
                    let same_slot = old_plan
                        .extra_nics
                        .get(idx)
                        .map(|o| o.network == new_nic.network)
                        .unwrap_or(false);
                    if !same_slot {
                        self.hotplug_vm_nic(id, vm.vmm, nic_idx, new_nic).await?;
                        added += 1;
                    }
                }
            }
            Workload::Lxc(_) => {
                let lxc_pid = self.lxc_container_pid(id).await?;
                for (idx, old_nic) in old_plan.extra_nics.iter().enumerate() {
                    let nic_idx = idx + 1;
                    let same_slot = new_plan
                        .extra_nics
                        .get(idx)
                        .map(|n| n.network == old_nic.network)
                        .unwrap_or(false);
                    if !same_slot {
                        hotunplug_lxc_nic(lxc_pid, nic_idx).await?;
                        removed += 1;
                    }
                }
                for (idx, new_nic) in new_plan.extra_nics.iter().enumerate() {
                    let nic_idx = idx + 1;
                    let same_slot = old_plan
                        .extra_nics
                        .get(idx)
                        .map(|o| o.network == new_nic.network)
                        .unwrap_or(false);
                    if !same_slot {
                        hotplug_lxc_nic(id, lxc_pid, nic_idx, new_nic).await?;
                        added += 1;
                    }
                }
                let cfg_path = self.lxc_paths.lxc_root.join(id).join("config");
                let _ = fs::write(cfg_path, &new_plan.config_preview);
            }
            Workload::Oci(_) | Workload::Kubernetes(_) => return Ok(None),
        }

        info!(workload = id, added, removed, "live-reconciled workload extra NICs");
        let summary = match (added, removed) {
            (a, 0) if a > 0 => format!("hot-plugged {a} NIC{} live", if a == 1 { "" } else { "s" }),
            (0, r) if r > 0 => format!("hot-unplugged {r} NIC{} live", if r == 1 { "" } else { "s" }),
            (a, r) => format!("hot-plugged {a} and unplugged {r} NICs live"),
        };
        Ok(Some(summary))
    }

    async fn hotplug_vm_nic(
        &self,
        id: &str,
        vmm: VmmKind,
        nic_idx: usize,
        nic: &PlannedNic,
    ) -> Result<(), String> {
        self.ensure_vm_tap(&nic.tap, &nic.bridge, nic.gateway, nic.prefix_len)
            .await?;
        match vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                let body = serde_json::json!({
                    "id": format!("klyro_net{nic_idx}"),
                    "tap": nic.tap,
                    "mac": nic.mac,
                });
                ch_api_put(&sock, "/api/v1/vm.add-net", &body).await
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let netdev = serde_json::json!({
                    "execute": "netdev_add",
                    "arguments": {
                        "type": "tap",
                        "id": format!("net{nic_idx}"),
                        "ifname": nic.tap,
                        "script": "no",
                        "downscript": "no"
                    }
                });
                let mut dev_args = serde_json::json!({
                    "driver": "virtio-net-pci",
                    "id": format!("nic{nic_idx}"),
                    "netdev": format!("net{nic_idx}"),
                    "mac": nic.mac
                });
                if nic_idx <= 4
                    && let Some(obj) = dev_args.as_object_mut()
                {
                    obj.insert("bus".into(), serde_json::json!(format!("klyro_hp{nic_idx}")));
                }
                let dev = serde_json::json!({
                    "execute": "device_add",
                    "arguments": dev_args
                });
                qmp_execute(&sock, &[netdev, dev]).await
            }
        }
    }

    async fn hotunplug_vm_nic(
        &self,
        id: &str,
        vmm: VmmKind,
        nic_idx: usize,
        nic: &PlannedNic,
    ) -> Result<(), String> {
        match vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                let body = serde_json::json!({ "id": format!("klyro_net{nic_idx}") });
                ch_api_put(&sock, "/api/v1/vm.remove-device", &body).await?;
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                let del_dev = serde_json::json!({
                    "execute": "device_del",
                    "arguments": { "id": format!("nic{nic_idx}") }
                });
                qmp_execute(&sock, &[del_dev]).await?;
                tokio::time::sleep(Duration::from_millis(150)).await;
                let del_net = serde_json::json!({
                    "execute": "netdev_del",
                    "arguments": { "id": format!("net{nic_idx}") }
                });
                if let Err(err) = qmp_execute(&sock, &[del_net]).await {
                    warn!(workload = id, nic = nic_idx, error = %err, "QEMU netdev_del warning after device_del");
                }
            }
        }
        let _ = Command::new("ip")
            .args(["link", "del", &nic.tap])
            .status()
            .await;
        Ok(())
    }

    async fn lxc_container_pid(&self, id: &str) -> Result<u32, String> {
        let out = Command::new("lxc-info")
            .args([
                "-P",
                &self.lxc_paths.lxc_root.display().to_string(),
                "-n",
                id,
                "-pH",
            ])
            .output()
            .await
            .map_err(|e| format!("failed to query lxc-info PID for '{id}': {e}"))?;
        let pid_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
        pid_str
            .parse::<u32>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| format!("LXC container '{id}' has no active PID"))
    }
}

fn nics_match(a: &[PlannedNic], b: &[PlannedNic]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.network == y.network)
}

async fn hotplug_lxc_nic(
    id: &str,
    pid: u32,
    nic_idx: usize,
    nic: &PlannedNic,
) -> Result<(), String> {
    klyro_sdn::ensure_sdn_bridge(&nic.bridge, nic.gateway, nic.prefix_len).await?;
    let mut hash = 0x811c_9dc5_u32;
    for b in format!("{id}:lxc{nic_idx}").as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let host_veth = format!("nxl{:08x}", hash);
    let peer_veth = format!("nxg{:08x}", hash);
    let guest_if = format!("eth{nic_idx}");
    let script = format!(
        "set -e; \
         ip link del {host_veth} >/dev/null 2>&1 || true; \
         ip link add {host_veth} type veth peer name {peer_veth}; \
         ip link set {host_veth} master {} up; \
         ip link set {peer_veth} netns {pid} name {guest_if}; \
         nsenter -t {pid} -n ip addr add {}/{} dev {guest_if}; \
         nsenter -t {pid} -n ip link set {guest_if} up",
        nic.bridge, nic.ip, nic.prefix_len
    );
    let out = Command::new("sh")
        .args(["-c", &script])
        .output()
        .await
        .map_err(|e| format!("failed to hot-plug LXC NIC {guest_if}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "LXC NIC hot-plug failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

async fn hotunplug_lxc_nic(pid: u32, nic_idx: usize) -> Result<(), String> {
    let guest_if = format!("eth{nic_idx}");
    let out = Command::new("nsenter")
        .args(["-t", &pid.to_string(), "-n", "ip", "link", "del", &guest_if])
        .output()
        .await
        .map_err(|e| format!("failed to hot-unplug LXC NIC {guest_if}: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !stderr.contains("Cannot find device") {
            return Err(format!("LXC NIC hot-unplug failed: {}", stderr.trim()));
        }
    }
    Ok(())
}

/// Sends an HTTP/1.1 `PUT` JSON request over a Cloud Hypervisor Unix domain API socket.
/// Parses headers + `Content-Length` directly instead of waiting for EOF so Cloud Hypervisor's
/// keep-alive `micro_http` server never causes a read timeout.
pub(crate) async fn ch_api_put(
    sock: &Path,
    endpoint: &str,
    body: &serde_json::Value,
) -> Result<(), String> {
    let payload = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let req = if payload.is_empty() {
        format!("PUT {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
    } else {
        format!(
            "PUT {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        )
    };
    let stream = tokio::time::timeout(Duration::from_secs(3), UnixStream::connect(sock))
        .await
        .map_err(|_| format!("timed out connecting to Cloud Hypervisor socket '{}'", sock.display()))?
        .map_err(|e| format!("cannot connect to Cloud Hypervisor socket '{}': {e}", sock.display()))?;
    let (read_half, mut write_half) = stream.into_split();
    write_half
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("Cloud Hypervisor API write failed: {e}"))?;

    let mut reader = BufReader::new(read_half);
    let mut status_line = String::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut status_line))
        .await
        .map_err(|_| "Cloud Hypervisor API response timed out".to_string())?
        .map_err(|e| format!("Cloud Hypervisor API read failed: {e}"))?;

    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let mut content_length: usize = 0;
    loop {
        let mut hdr = String::new();
        let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut hdr))
            .await
            .map_err(|_| "Cloud Hypervisor API header read timed out".to_string())?
            .map_err(|e| format!("Cloud Hypervisor API read failed: {e}"))?;
        if n == 0 || hdr == "\r\n" || hdr == "\n" {
            break;
        }
        if let Some((k, v)) = hdr.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
            && let Ok(len) = v.trim().parse::<usize>()
        {
            content_length = len;
        }
    }

    let mut resp_body = vec![0u8; content_length.min(64 * 1024)];
    if !resp_body.is_empty() {
        tokio::time::timeout(Duration::from_secs(5), reader.read_exact(&mut resp_body))
            .await
            .map_err(|_| "Cloud Hypervisor API body read timed out".to_string())?
            .map_err(|e| format!("Cloud Hypervisor API body read failed: {e}"))?;
    }

    if (200..300).contains(&code) {
        Ok(())
    } else {
        let body_text = String::from_utf8_lossy(&resp_body);
        let detail = body_text.trim();
        let msg = if detail.is_empty() {
            status_line.trim()
        } else {
            detail
        };
        Err(format!("Cloud Hypervisor {endpoint} failed (HTTP {code}): {msg}"))
    }
}

/// Executes one or more QMP JSON-RPC commands over a QEMU Unix socket.
pub(crate) async fn qmp_execute(sock: &Path, commands: &[serde_json::Value]) -> Result<(), String> {
    let stream = tokio::time::timeout(Duration::from_secs(3), UnixStream::connect(sock))
        .await
        .map_err(|_| format!("timed out connecting to QEMU QMP socket '{}'", sock.display()))?
        .map_err(|e| format!("cannot connect to QEMU QMP socket '{}': {e}", sock.display()))?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    // 1. Read QMP greeting
    tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut line))
        .await
        .map_err(|_| "QMP greeting timed out".to_string())?
        .map_err(|e| format!("QMP greeting read failed: {e}"))?;

    // 2. Negotiate capabilities
    let mut all_cmds = Vec::with_capacity(commands.len() + 1);
    all_cmds.push(serde_json::json!({ "execute": "qmp_capabilities" }));
    all_cmds.extend(commands.iter().cloned());

    for cmd in all_cmds {
        let wire = format!("{cmd}\n");
        write_half
            .write_all(wire.as_bytes())
            .await
            .map_err(|e| format!("QMP write failed: {e}"))?;
        loop {
            line.clear();
            let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
                .await
                .map_err(|_| "QMP response timed out".to_string())?
                .map_err(|e| format!("QMP read failed: {e}"))?;
            if n == 0 {
                return Err("QMP socket closed unexpectedly".into());
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if val.get("event").is_some() {
                continue;
            }
            if let Some(err) = val.get("error") {
                let desc = err
                    .get("desc")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown QMP error");
                return Err(format!("QEMU QMP error: {desc}"));
            }
            if val.get("return").is_some() {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn ch_api_put_handles_keepalive_unix_socket() {
        let sock = std::env::temp_dir().join(format!("klyro-ch-keepalive-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let srv = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let body = r#"{"id":"klyro_net1","bdf":"0000:00:05.0"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nServer: Cloud Hypervisor API\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            // Intentionally keep socket open (HTTP/1.1 keep-alive) to verify client doesn't hang!
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let res = ch_api_put(&sock, "/api/v1/vm.add-net", &serde_json::json!({"id": "klyro_net1"})).await;
        srv.abort();
        let _ = fs::remove_file(&sock);
        assert!(res.is_ok(), "expected Ok, got: {res:?}");
    }
}
