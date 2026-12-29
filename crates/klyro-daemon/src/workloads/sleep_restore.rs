use super::hotplug::ch_api_put;
use super::vm_net::ensure_host_mount_dirs;
use super::{RuntimeEntry, WorkloadState, WorkloadSummary, WorkloadSupervisor, tap_name_for};
use klyro_core::manifest::{VmWorkload, VmmKind, Workload};
use klyro_sdn::SplitDnsZone;
use std::fs::{self, OpenOptions};
use std::process::Stdio;
use tokio::process::Command;
use tracing::{info, warn};

impl WorkloadSupervisor {
    async fn try_restore_ch_from_sleep(
        &self,
        id: &str,
        vm: &VmWorkload,
        workload: &Workload,
        dns_zone: &SplitDnsZone,
    ) -> Result<WorkloadSummary, String> {
        let plan = self.plan(id, workload)?;
        if !plan.dns_name.is_empty() {
            dns_zone.register(&plan.dns_name, plan.ip);
        }

        let ram_dir = self.sleep_ram_dir(id);
        if !ram_dir.join("config.json").is_file() {
            return Err("sleep RAM snapshot missing config.json".into());
        }

        fs::create_dir_all(&self.pids_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.logs_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.vmm.run_dir).map_err(|e| e.to_string())?;

        ensure_host_mount_dirs(&vm.mounts)?;

        let ch_sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
        if ch_sock.exists() {
            super::systemd::stop_systemd_unit(&super::systemd::vm_scope_unit(id), true).await;
            let sock_pattern = format!("/{id}.(ch|qmp).sock");
            let _ = Command::new("pkill")
                .args(["-KILL", "-f", &sock_pattern])
                .status()
                .await;
            let _ = fs::remove_file(&ch_sock);
        }
        if !vm.mounts.is_empty() {
            self.cleanup_vm_virtiofsd(id).await;
        }
        let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.serial.sock")));

        let tap = tap_name_for(id);
        self.ensure_vm_tap(&tap, &plan.bridge, plan.gateway, plan.prefix_len)
            .await?;
        for nic in &plan.extra_nics {
            self.ensure_vm_tap(&nic.tap, &nic.bridge, nic.gateway, nic.prefix_len)
                .await?;
        }
        self.spawn_vm_virtiofsd(id, vm).await?;

        let log_file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&plan.log_path)
            .map_err(|e| e.to_string())?;
        let stderr_file = log_file.try_clone().map_err(|e| e.to_string())?;

        let ch_args = vec!["--api-socket".to_string(), ch_sock.display().to_string()];
        let mut child = super::systemd::build_vm_command(
            id,
            plan.vcpus,
            plan.memory_bytes,
            "cloud-hypervisor",
            &ch_args,
        )
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(|e| format!("failed to spawn cloud-hypervisor for restore: {e}"))?;

        let mut ready = false;
        for _ in 0..200 {
            if let Ok(Some(st)) = child.try_wait() {
                return Err(format!("cloud-hypervisor exited before restore ({st})"));
            }
            if ch_sock.exists() {
                ready = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        if !ready {
            let _ = child.kill().await;
            return Err("timed out waiting for cloud-hypervisor restore socket".into());
        }

        let restore_body = serde_json::json!({
            "source_url": format!("file://{}", ram_dir.display()),
            "prefault": false
        });
        if let Err(err) = ch_api_put(&ch_sock, "/api/v1/vm.restore", &restore_body).await {
            let _ = child.kill().await;
            self.stop_vm_runtime(id, vm, child.id(), true).await;
            return Err(format!("vm.restore failed: {err}"));
        }
        if let Err(err) = ch_api_put(&ch_sock, "/api/v1/vm.resume", &serde_json::Value::Null).await {
            let _ = child.kill().await;
            self.stop_vm_runtime(id, vm, child.id(), true).await;
            return Err(format!("vm.resume failed: {err}"));
        }

        let serial_sock = self.vmm.run_dir.join(format!("{id}.serial.sock"));
        if serial_sock.exists() {
            self.console
                .attach_vm_serial(id, serial_sock, plan.log_path.clone());
        }

        let pid = child.id().unwrap_or(0);
        if pid > 0 {
            let _ = fs::write(self.pid_path(id), format!("{pid}\n"));
        }
        self.set_entry(
            id,
            RuntimeEntry {
                state: WorkloadState::Running,
                pid: (pid > 0).then_some(pid),
                ip: Some(plan.ip),
                last_error: None,
            },
        );
        self.spawn_vm_reaper(id, child, plan.ip);
        self.clear_sleep_state(id);
        self.touch_activity(id);

        let mut summary = self.summary(id, workload)?;
        summary.message = format!("Woke '{id}' instantly from saved RAM + disk state.");
        info!(workload = id, pid, "woke VM via instant RAM restore");
        Ok(summary)
    }

    /// Wakes a sleeping (or stopped) workload, coalescing concurrent wake requests safely.
    /// Uses Cloud Hypervisor RAM+disk instant restore when available, falling back cleanly
    /// to normal start if restore is unavailable or stale.
    pub async fn wake_workload(
        &self,
        id: &str,
        workload: &Workload,
        dns_zone: &SplitDnsZone,
    ) -> Result<WorkloadSummary, String> {
        let lock = self.wake_lock_for(id).await;
        let _guard = lock.lock().await;

        if self.refresh_entry(id).state == WorkloadState::Running {
            self.touch_activity(id);
            let mut summary = self.summary(id, workload)?;
            summary.message = format!("Workload '{id}' is already awake.");
            return Ok(summary);
        }

        if let Workload::Vm(vm) = workload
            && let Some(meta) = self.read_sleep_meta(id)
            && meta.sleeping
            && meta.has_ram_snapshot
            && vm.vmm == VmmKind::CloudHypervisor
        {
            match self.try_restore_ch_from_sleep(id, vm, workload, dns_zone).await {
                Ok(summary) => return Ok(summary),
                Err(err) => {
                    warn!(workload = id, error = %err, "instant RAM wake failed; falling back to cold start");
                    self.clear_sleep_state(id);
                }
            }
        } else {
            self.clear_sleep_state(id);
        }

        let mut summary = self.start(id, workload, dns_zone, false).await?;
        self.touch_activity(id);
        summary.message = format!("Woke '{id}' from sleep.");
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sleep::SleepMeta;
    use super::*;
    use crate::system::ConsoleManager;

    #[test]
    fn sleep_meta_persists_and_hydrates_sleeping_state_on_boot() {
        let dir = std::env::temp_dir().join(format!("klyro_sleep_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let sup = WorkloadSupervisor::new(&dir, ConsoleManager::new());
        let meta = SleepMeta {
            sleeping: true,
            has_ram_snapshot: true,
            vmm: Some(VmmKind::CloudHypervisor),
            slept_at_ms: 1_700_000_000_000,
            note: "Suspended RAM + disk".into(),
        };
        sup.write_sleep_meta("web_vm", &meta).unwrap();
        assert_eq!(sup.read_sleep_meta("web_vm"), Some(meta.clone()));

        let reloaded = WorkloadSupervisor::new(&dir, ConsoleManager::new());
        let entry = reloaded.refresh_entry("web_vm");
        assert_eq!(entry.state, WorkloadState::Sleeping);

        reloaded.clear_sleep_state("web_vm");
        assert_eq!(reloaded.read_sleep_meta("web_vm"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sleep_rejects_vms_over_8_gib_memory() {
        use klyro_core::manifest::{OffloadHooks, Resources, VmWorkload};
        use klyro_core::types::{ByteSize, MountMap, NetworkRef};

        let dir = std::env::temp_dir().join(format!("klyro_sleep_limit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sup = WorkloadSupervisor::new(&dir, ConsoleManager::new());

        sup.set_entry(
            "big_vm",
            RuntimeEntry {
                state: WorkloadState::Running,
                pid: Some(std::process::id()),
                ip: None,
                last_error: None,
            },
        );
        let big_wk = Workload::Vm(VmWorkload {
            vmm: VmmKind::CloudHypervisor,
            image: "debian-12-cloud".into(),
            cloud_init: None,
            network: NetworkRef::parse("sdn.default").unwrap(),
            extra_networks: Vec::new(),
            dns_name: None,
            resources: Resources {
                vcpus: 4,
                memory: ByteSize::parse("16GiB").unwrap(),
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
        });

        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt.block_on(sup.sleep_workload("big_vm", &big_wk)).unwrap_err();
        assert!(err.contains("8 GiB"));
        let _ = fs::remove_dir_all(&dir);
    }
}
