use super::hotplug::{ch_api_put, qmp_execute};
use super::{WorkloadState, WorkloadSupervisor};
use crate::system::now_unix_ms;
use klyro_core::manifest::{VmmKind, Workload};
use klyro_sdn::SplitDnsZone;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmCheckpoint {
    pub id: String,
    pub workload_id: String,
    pub label: String,
    pub vmm: String,
    pub includes_ram: bool,
    pub ram_bytes: u64,
    pub disk_bytes: u64,
    pub total_bytes: u64,
    pub created_at_ms: u64,
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    let mut sum = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for e in entries.flatten() {
            sum = sum.saturating_add(dir_size_bytes(&e.path()));
        }
    }
    sum
}

pub(crate) async fn cow_copy_file(src: &Path, dst: &Path) -> Result<u64, String> {
    if let Some(parent) = dst.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let mut tmp_os = dst.as_os_str().to_os_string();
    tmp_os.push(".part");
    let tmp = PathBuf::from(tmp_os);
    let out = Command::new("cp")
        .args(["--reflink=auto", "--sparse=always"])
        .arg(src)
        .arg(&tmp)
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {}
        _ => {
            let _ = tokio::fs::remove_file(&tmp).await;
            tokio::fs::copy(src, &tmp)
                .await
                .map_err(|e| format!("copy {} -> {} failed: {e}", src.display(), dst.display()))?;
        }
    }
    tokio::fs::rename(&tmp, dst)
        .await
        .map_err(|e| format!("finalize {}: {e}", dst.display()))?;
    Ok(tokio::fs::metadata(dst).await.map(|m| m.len()).unwrap_or(0))
}

impl WorkloadSupervisor {
    pub fn checkpoints_dir(&self, id: &str) -> PathBuf {
        self.disks_dir
            .parent()
            .unwrap_or(&self.disks_dir)
            .join("checkpoints")
            .join(id)
    }

    pub fn is_vm_paused(&self, id: &str) -> bool {
        self.paused_vms
            .read()
            .map(|s| s.contains(id))
            .unwrap_or(false)
    }

    fn set_vm_paused(&self, id: &str, paused: bool) {
        if let Ok(mut guard) = self.paused_vms.write() {
            if paused {
                guard.insert(id.to_string());
            } else {
                guard.remove(id);
            }
        }
    }

    pub async fn pause_vm(&self, id: &str, workload: &Workload) -> Result<String, String> {
        let Workload::Vm(vm) = workload else {
            return Err("live pause is only supported on VM workloads".into());
        };
        let entry = self.refresh_entry(id);
        if entry.state != WorkloadState::Running {
            return Err(format!("VM '{id}' is not running"));
        }
        match vm.vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                ch_api_put(&sock, "/api/v1/vm.pause", &serde_json::Value::Null).await?;
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                qmp_execute(&sock, &[serde_json::json!({ "execute": "stop" })]).await?;
            }
        }
        self.set_vm_paused(id, true);
        Ok(format!("Paused VM '{id}' execution (RAM frozen)"))
    }

    pub async fn resume_vm(&self, id: &str, workload: &Workload) -> Result<String, String> {
        let Workload::Vm(vm) = workload else {
            return Err("live resume is only supported on VM workloads".into());
        };
        let entry = self.refresh_entry(id);
        if entry.state != WorkloadState::Running {
            return Err(format!("VM '{id}' is not running"));
        }
        match vm.vmm {
            VmmKind::CloudHypervisor => {
                let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                ch_api_put(&sock, "/api/v1/vm.resume", &serde_json::Value::Null).await?;
            }
            VmmKind::Qemu => {
                let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                qmp_execute(&sock, &[serde_json::json!({ "execute": "cont" })]).await?;
            }
        }
        self.set_vm_paused(id, false);
        Ok(format!("Resumed VM '{id}' execution"))
    }

    pub fn list_checkpoints(&self, id: &str) -> Vec<VmCheckpoint> {
        let root = self.checkpoints_dir(id);
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(&root) else {
            return out;
        };
        for entry in entries.flatten() {
            let meta_path = entry.path().join("meta.json");
            if let Ok(raw) = fs::read_to_string(&meta_path)
                && let Ok(rec) = serde_json::from_str::<VmCheckpoint>(&raw)
            {
                out.push(rec);
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        out
    }

    /// Captures a VM checkpoint: optionally freezes live RAM + device state via Cloud Hypervisor
    /// or QEMU QMP alongside a copy-on-write clone of the VM's root disk.
    pub async fn create_checkpoint(
        &self,
        id: &str,
        workload: &Workload,
        label: String,
        include_ram: bool,
    ) -> Result<VmCheckpoint, String> {
        let Workload::Vm(vm) = workload else {
            return Err("live checkpoints are only supported on VM workloads".into());
        };
        let ckpt_id = format!("ckpt-{}", now_unix_ms());
        let ckpt_dir = self.checkpoints_dir(id).join(&ckpt_id);
        fs::create_dir_all(&ckpt_dir).map_err(|e| format!("mkdir checkpoint dir: {e}"))?;

        let entry = self.refresh_entry(id);
        let running = entry.state == WorkloadState::Running;
        let was_paused = self.is_vm_paused(id);
        let mut includes_ram = false;
        let mut ram_bytes = 0u64;

        if running && include_ram {
            if !was_paused {
                let _ = self.pause_vm(id, workload).await;
            }
            let ram_res = match vm.vmm {
                VmmKind::CloudHypervisor => {
                    let ram_dir = ckpt_dir.join("ram");
                    fs::create_dir_all(&ram_dir).map_err(|e| e.to_string())?;
                    let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                    let body = serde_json::json!({
                        "destination_url": format!("file://{}", ram_dir.display())
                    });
                    ch_api_put(&sock, "/api/v1/vm.snapshot", &body)
                        .await
                        .map(|_| dir_size_bytes(&ram_dir))
                }
                VmmKind::Qemu => {
                    let ram_file = ckpt_dir.join("ram.state");
                    let sock = self.vmm.run_dir.join(format!("{id}.qmp.sock"));
                    let mig = serde_json::json!({
                        "execute": "migrate",
                        "arguments": { "uri": format!("exec:cat > {}", ram_file.display()) }
                    });
                    qmp_execute(&sock, &[mig]).await.map(|_| {
                        fs::metadata(&ram_file).map(|m| m.len()).unwrap_or(0)
                    })
                }
            };
            match ram_res {
                Ok(bytes) => {
                    includes_ram = true;
                    ram_bytes = bytes;
                }
                Err(err) => {
                    if !was_paused {
                        let _ = self.resume_vm(id, workload).await;
                    }
                    let _ = fs::remove_dir_all(&ckpt_dir);
                    return Err(format!("failed to capture live RAM state: {err}"));
                }
            }
        }

        let src_disk = self.disks_dir.join(format!("{id}.raw"));
        let disk_bytes = if src_disk.is_file() {
            cow_copy_file(&src_disk, &ckpt_dir.join("disk.raw")).await?
        } else {
            0
        };

        if running && include_ram && !was_paused {
            let _ = self.resume_vm(id, workload).await;
        }

        let rec = VmCheckpoint {
            id: ckpt_id,
            workload_id: id.to_string(),
            label: if label.trim().is_empty() {
                "Checkpoint".into()
            } else {
                label.trim().to_string()
            },
            vmm: match vm.vmm {
                VmmKind::CloudHypervisor => "cloud_hypervisor".into(),
                VmmKind::Qemu => "qemu".into(),
            },
            includes_ram,
            ram_bytes,
            disk_bytes,
            total_bytes: ram_bytes.saturating_add(disk_bytes),
            created_at_ms: now_unix_ms(),
        };
        let meta = serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?;
        fs::write(ckpt_dir.join("meta.json"), meta).map_err(|e| e.to_string())?;
        Ok(rec)
    }

    /// Rewinds a VM back to a saved checkpoint's disk (+ restarts the VM cleanly).
    pub async fn restore_checkpoint(
        &self,
        id: &str,
        workload: &Workload,
        ckpt_id: &str,
        dns_zone: &SplitDnsZone,
        restart: bool,
    ) -> Result<VmCheckpoint, String> {
        let ckpt_dir = self.checkpoints_dir(id).join(ckpt_id);
        let meta_raw = fs::read_to_string(ckpt_dir.join("meta.json"))
            .map_err(|_| format!("checkpoint '{ckpt_id}' not found for '{id}'"))?;
        let rec: VmCheckpoint =
            serde_json::from_str(&meta_raw).map_err(|e| format!("corrupt checkpoint meta: {e}"))?;

        let _ = self.stop(id, workload, true).await;
        self.set_vm_paused(id, false);

        let saved_disk = ckpt_dir.join("disk.raw");
        if saved_disk.is_file() {
            let target_disk = self.disks_dir.join(format!("{id}.raw"));
            cow_copy_file(&saved_disk, &target_disk).await?;
        }

        if restart {
            self.start(id, workload, dns_zone, false).await?;
        }
        Ok(rec)
    }

    /// Clones a checkpoint's disk into a brand-new forked VM workload disk (`<data_dir>/disks/<new_id>.raw`).
    pub async fn clone_checkpoint_disk(
        &self,
        source_id: &str,
        ckpt_id: &str,
        new_id: &str,
    ) -> Result<bool, String> {
        let ckpt_dir = self.checkpoints_dir(source_id).join(ckpt_id);
        if !ckpt_dir.join("meta.json").is_file() {
            return Err(format!("checkpoint '{ckpt_id}' not found for '{source_id}'"));
        }
        let saved_disk = ckpt_dir.join("disk.raw");
        if !saved_disk.is_file() {
            return Ok(false);
        }
        let dst = self.disks_dir.join(format!("{new_id}.raw"));
        cow_copy_file(&saved_disk, &dst).await?;
        Ok(true)
    }

    pub fn delete_checkpoint(&self, id: &str, ckpt_id: &str) -> Result<(), String> {
        if ckpt_id.contains("..") || ckpt_id.contains('/') {
            return Err("invalid checkpoint ID".into());
        }
        let dir = self.checkpoints_dir(id).join(ckpt_id);
        if !dir.exists() {
            return Err(format!("checkpoint '{ckpt_id}' not found"));
        }
        fs::remove_dir_all(&dir).map_err(|e| format!("remove checkpoint: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::ConsoleManager;
    use klyro_core::manifest::{OffloadHooks, Resources, VmWorkload};
    use klyro_core::types::{ByteSize, MountMap, NetworkRef};

    fn dummy_vm() -> Workload {
        Workload::Vm(VmWorkload {
            vmm: VmmKind::CloudHypervisor,
            image: "debian-12-cloud".into(),
            cloud_init: None,
            network: NetworkRef::parse("sdn.default").unwrap(),
            extra_networks: Vec::new(),
            dns_name: None,
            resources: Resources {
                vcpus: 2,
                memory: ByteSize::parse("1GiB").unwrap(),
                gpu: None,
                pci_passthrough: Vec::new(),
            },
            disks: Vec::new(),
            mounts: MountMap::default(),
            offload_hooks: OffloadHooks::default(),
            start_on_boot: false,
            target_node: None,
            boot_order: Default::default(),
            cdrom_iso: None,
            mac_address: None,
        })
    }

    #[tokio::test]
    async fn creates_lists_branches_and_deletes_vm_checkpoints() {
        let dir = std::env::temp_dir().join(format!("klyro-ckpt-test-{}", now_unix_ms()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("disks")).unwrap();
        fs::write(dir.join("disks").join("base_vm.raw"), b"hello-disk-image").unwrap();

        let sup = WorkloadSupervisor::new(&dir, ConsoleManager::new());
        let wk = dummy_vm();
        let ckpt = sup
            .create_checkpoint("base_vm", &wk, "before upgrade".into(), false)
            .await
            .unwrap();
        assert!(!ckpt.includes_ram);
        assert_eq!(ckpt.disk_bytes, 16);
        assert_eq!(sup.list_checkpoints("base_vm").len(), 1);

        let cloned = sup
            .clone_checkpoint_disk("base_vm", &ckpt.id, "branch_vm")
            .await
            .unwrap();
        assert!(cloned);
        assert_eq!(
            fs::read(dir.join("disks").join("branch_vm.raw")).unwrap(),
            b"hello-disk-image"
        );

        sup.delete_checkpoint("base_vm", &ckpt.id).unwrap();
        assert!(sup.list_checkpoints("base_vm").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
