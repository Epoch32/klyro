use super::WorkloadSupervisor;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use tokio::process::Command;

impl WorkloadSupervisor {
    pub(crate) async fn prepare_vm_root_disk(&self, id: &str, image_ref: &str) -> Result<PathBuf, String> {
        // Explicit block devices / ZFS / LVM / offload URIs are attached directly.
        if image_ref.starts_with("zfs://")
            || image_ref.starts_with("lvm://")
            || image_ref.starts_with("offload.")
            || image_ref.starts_with("/dev/")
        {
            return Ok(PathBuf::from(image_ref));
        }

        // Reuse existing per-VM writable disk if already provisioned.
        let vm_disk = self.disks_dir.join(format!("{id}.raw"));
        if vm_disk.is_file() {
            return Ok(vm_disk);
        }

        let resolved = klyro_vmm::storage::resolve_disk_source(image_ref, &self.vmm.images_dir)
            .map_err(|e| e.to_string())?;
        let src = PathBuf::from(&resolved);
        if !src.is_file() {
            return Err(format!(
                "Base image '{image_ref}' not found in {} — download it first in Storage & Images.",
                self.vmm.images_dir
            ));
        }

        // ISO images are booted directly read-only without conversion.
        if src.extension().and_then(|e| e.to_str()) == Some("iso") {
            return Ok(src);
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
        fs::rename(&tmp, &vm_disk).map_err(|e| format!("finalize VM disk: {e}"))?;
        Ok(vm_disk)
    }

    pub fn reset_vm_disk(&self, id: &str) {
        let _ = fs::remove_file(self.disks_dir.join(format!("{id}.raw")));
    }

    pub(crate) async fn ensure_vm_tap(
        &self,
        tap: &str,
        gateway: Ipv4Addr,
        prefix_len: u8,
    ) -> Result<(), String> {
        let bridge = "nxbr0";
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

}

pub(crate) fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub(crate) fn tap_name_for(id: &str) -> String {
    let mut hash = 0x811c_9dc5_u32;
    for b in id.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("nxtap{:08x}", hash)
}
