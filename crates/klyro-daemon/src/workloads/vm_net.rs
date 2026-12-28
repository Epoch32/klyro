use super::WorkloadSupervisor;
use klyro_core::manifest::{MountSpec, VmWorkload, VmmKind};
use klyro_core::types::MountMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

impl WorkloadSupervisor {
    pub(crate) async fn prepare_vm_root_disk(
        &self,
        id: &str,
        image_ref: &str,
    ) -> Result<(PathBuf, Option<PathBuf>), String> {
        // Explicit block devices / ZFS / LVM / offload URIs are attached directly.
        if image_ref.starts_with("zfs://")
            || image_ref.starts_with("lvm://")
            || image_ref.starts_with("offload.")
            || image_ref.starts_with("/dev/")
        {
            return Ok((PathBuf::from(image_ref), None));
        }

        let resolved = klyro_vmm::storage::resolve_disk_source(image_ref, &self.vmm.images_dir)
            .map_err(|e| e.to_string())?;
        let src = PathBuf::from(&resolved);
        let is_iso = src.extension().and_then(|e| e.to_str()) == Some("iso");

        // Reuse existing per-VM writable disk if already provisioned.
        let vm_disk = self.disks_dir.join(format!("{id}.raw"));
        if vm_disk.is_file() {
            let iso = if is_iso && src.is_file() { Some(src) } else { None };
            return Ok((vm_disk, iso));
        }

        if !src.is_file() {
            return Err(format!(
                "Base image '{image_ref}' not found in {} — download it first in Storage & Images.",
                self.vmm.images_dir
            ));
        }

        // ISO installer images get a sparse 32 GiB writable root disk + CD-ROM ISO attached.
        if is_iso {
            let file = fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&vm_disk)
                .map_err(|e| format!("failed to allocate sparse VM disk: {e}"))?;
            file.set_len(32 * 1024 * 1024 * 1024)
                .map_err(|e| format!("failed to size sparse VM disk: {e}"))?;
            return Ok((vm_disk, Some(src)));
        }

        // Convert qcow2/img to an isolated per-VM raw disk via qemu-img, or reflink-copy if raw.
        let tmp = self.disks_dir.join(format!("{id}.raw.part"));
        let needs_convert = matches!(
            src.extension().and_then(|e| e.to_str()),
            Some("qcow2" | "img")
        );
        if needs_convert {
            let out = Command::new("qemu-img")
                .args(["convert", "-O", "raw"])
                .arg(&src)
                .arg(&tmp)
                .output()
                .await
                .map_err(|e| {
                    format!(
                        "failed to run qemu-img to convert '{}': {e} (install qemu-utils)",
                        src.display()
                    )
                })?;
            if !out.status.success() {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "qemu-img convert failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        } else {
            let out = Command::new("cp")
                .args(["--reflink=auto"])
                .arg(&src)
                .arg(&tmp)
                .output()
                .await
                .map_err(|e| format!("failed to clone VM disk: {e}"))?;
            if !out.status.success() {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "failed to clone VM disk: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
        // Ensure cloud images (which often ship at ~2 GiB) have at least a 20 GiB sparse virtual
        // disk so cloud-init's growpart/resizefs expands `/` automatically on first boot.
        const MIN_VM_DISK_BYTES: u64 = 20 * 1024 * 1024 * 1024;
        if let Ok(meta) = fs::metadata(&tmp)
            && meta.len() < MIN_VM_DISK_BYTES
            && let Ok(f) = fs::OpenOptions::new().write(true).open(&tmp)
        {
            let _ = f.set_len(MIN_VM_DISK_BYTES);
        }
        fs::rename(&tmp, &vm_disk).map_err(|e| format!("finalize VM disk: {e}"))?;
        Ok((vm_disk, None))
    }

    pub fn reset_vm_disk(&self, id: &str) {
        let _ = fs::remove_file(self.disks_dir.join(format!("{id}.raw")));
    }

    pub(crate) async fn ensure_vm_tap(
        &self,
        tap: &str,
        bridge: &str,
        gateway: Ipv4Addr,
        prefix_len: u8,
    ) -> Result<(), String> {
        klyro_sdn::ensure_sdn_bridge(bridge, gateway, prefix_len).await?;
        let script = format!(
            "set -e; \
             ip link del {tap} >/dev/null 2>&1 || true; \
             ip tuntap add dev {tap} mode tap && ip link set {tap} master {bridge} && ip link set {tap} up"
        );
        let out = Command::new("sh")
            .args(["-c", &script])
            .output()
            .await
            .map_err(|e| format!("failed to configure VM TAP '{tap}': {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "failed to set up SDN TAP '{tap}' on '{bridge}': {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    }

    pub(crate) async fn cleanup_vm_virtiofsd(&self, id: &str) {
        for idx in 0..8 {
            super::systemd::stop_systemd_unit(&super::systemd::virtiofs_scope_unit(id, idx), true)
                .await;
        }
        let pattern = format!("/{id}-fs-");
        let _ = Command::new("pkill")
            .args(["-KILL", "-f", &pattern])
            .status()
            .await;
        if let Ok(rd) = fs::read_dir(&self.vmm.run_dir) {
            let prefix = format!("{id}-fs-");
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(&prefix) && name.ends_with(".sock") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    pub(crate) async fn spawn_vm_virtiofsd(&self, id: &str, vm: &VmWorkload) -> Result<(), String> {
        if !matches!(vm.vmm, VmmKind::CloudHypervisor) || vm.mounts.is_empty() {
            return Ok(());
        }
        let Some(bin) = find_virtiofsd_binary() else {
            return Err(
                "virtiofsd is required for Cloud Hypervisor shared folders — install 'virtiofsd' on the host or switch this VM to QEMU/KVM in Resources & Mounts"
                    .into(),
            );
        };

        for (idx, (_guest_path, mount)) in vm.mounts.iter().enumerate() {
            let host_path = klyro_vmm::resolve_host_mount_path(&mount.source);
            let sock = self.vmm.run_dir.join(format!("{id}-fs-{idx}.sock"));
            let _ = fs::remove_file(&sock);
            let sock_str = sock.display().to_string();
            let args = [
                "--socket-path",
                sock_str.as_str(),
                "--shared-dir",
                host_path.as_str(),
                "--sandbox",
                "none",
                "--cache",
                "auto",
            ];
            let mut child = super::systemd::build_virtiofs_command(id, idx, &bin, &args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("failed to spawn virtiofsd for '{host_path}': {e}"))?;

            let mut ready = false;
            for _ in 0..40 {
                if sock.exists() {
                    ready = true;
                    break;
                }
                if let Ok(Some(st)) = child.try_wait() {
                    let out = child.wait_with_output().await.ok();
                    let stderr = out
                        .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                        .unwrap_or_default();
                    return Err(format!(
                        "virtiofsd exited ({st}) for '{host_path}'{}",
                        if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        }
                    ));
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            if !ready {
                let _ = child.kill().await;
                return Err(format!(
                    "timed out waiting for virtiofsd socket '{}' for '{host_path}'",
                    sock.display()
                ));
            }
            // Reap virtiofsd cleanly in the background when the VM stops it.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Ok(())
    }
}

pub(crate) fn ensure_host_mount_dirs(mounts: &MountMap<MountSpec>) -> Result<(), String> {
    for spec in mounts.values() {
        if spec.source.starts_with("offload.") {
            continue;
        }
        let host_path = klyro_vmm::resolve_host_mount_path(&spec.source);
        if host_path.starts_with('/') {
            fs::create_dir_all(&host_path).map_err(|e| {
                format!("failed to create host mount directory '{host_path}': {e}")
            })?;
        }
    }
    Ok(())
}

fn find_virtiofsd_binary() -> Option<PathBuf> {
    let candidates = [
        "/usr/libexec/virtiofsd",
        "/usr/lib/virtiofsd",
        "/usr/lib/qemu/virtiofsd",
        "/usr/bin/virtiofsd",
        "/usr/sbin/virtiofsd",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in path_env.split(':') {
            let p = Path::new(dir).join("virtiofsd");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub(crate) fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub(crate) fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5_u32;
    for b in bytes {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

pub(crate) fn tap_name_for(id: &str) -> String {
    format!("nxtap{:08x}", fnv1a_32(id.as_bytes()))
}

pub(crate) fn tap_name_for_nic(id: &str, nic_index: usize) -> String {
    if nic_index == 0 {
        tap_name_for(id)
    } else {
        tap_name_for(&format!("{id}:nic{nic_index}"))
    }
}
