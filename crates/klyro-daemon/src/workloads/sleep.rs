use super::hotplug::ch_api_put;
use super::{
    RuntimeEntry, WorkloadState, WorkloadSummary, WorkloadSupervisor, process_alive, tap_name_for,
    tap_name_for_nic,
};
use crate::system::now_unix_ms;
use klyro_core::manifest::{VmWorkload, VmmKind, Workload};
use klyro_lxc::plan_lxc_stop;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::process::Command;
use tracing::{info, warn};

pub const MAX_VM_SLEEP_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Persisted hibernation/sleep state stored under `<data_dir>/sleep/<id>/meta.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SleepMeta {
    pub sleeping: bool,
    pub has_ram_snapshot: bool,
    #[serde(default)]
    pub vmm: Option<VmmKind>,
    pub slept_at_ms: u64,
    #[serde(default)]
    pub note: String,
}

pub(crate) fn read_sleep_meta_at(sleep_dir: &Path, id: &str) -> Option<SleepMeta> {
    let raw = fs::read_to_string(sleep_dir.join(id).join("meta.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Per-workload sleep & wake policy stored in `<data_dir>/sleep/policies.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SleepPolicy {
    #[serde(default = "klyro_core::default_true")]
    pub wake_on_packet: bool,
    #[serde(default)]
    pub idle_sleep_mins: Option<u32>,
}

impl Default for SleepPolicy {
    fn default() -> Self {
        Self {
            wake_on_packet: true,
            idle_sleep_mins: None,
        }
    }
}

pub(crate) fn load_sleep_policies(sleep_dir: &Path) -> BTreeMap<String, SleepPolicy> {
    fs::read_to_string(sleep_dir.join("policies.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

impl WorkloadSupervisor {
    fn sleep_workload_dir(&self, id: &str) -> PathBuf {
        self.sleep_dir.join(id)
    }

    pub(super) fn sleep_ram_dir(&self, id: &str) -> PathBuf {
        self.sleep_workload_dir(id).join("ram")
    }

    /// Reads persisted sleep metadata for a workload if present.
    pub fn read_sleep_meta(&self, id: &str) -> Option<SleepMeta> {
        read_sleep_meta_at(&self.sleep_dir, id)
    }

    pub(super) fn write_sleep_meta(&self, id: &str, meta: &SleepMeta) -> Result<(), String> {
        let dir = self.sleep_workload_dir(id);
        fs::create_dir_all(&dir).map_err(|e| format!("create sleep dir failed: {e}"))?;
        klyro_core::util::save_json_atomic(&dir.join("meta.json"), meta, None)
    }

    /// Removes all persisted sleep metadata and RAM snapshot artifacts for `id`.
    pub fn clear_sleep_state(&self, id: &str) {
        let _ = fs::remove_file(self.sleep_workload_dir(id).join("meta.json"));
        let _ = fs::remove_dir_all(self.sleep_ram_dir(id));
        let _ = fs::remove_dir(self.sleep_workload_dir(id));
        self.sleep_notify.notify_waiters();
    }

    /// Returns the persisted sleep policy for `id` (defaults to `wake_on_packet = true`).
    pub fn sleep_policy(&self, id: &str) -> SleepPolicy {
        self.sleep_policies
            .read()
            .ok()
            .and_then(|m| m.get(id).cloned())
            .unwrap_or_default()
    }

    /// Updates and persists the per-workload sleep policy, waking any listener changes.
    pub fn set_sleep_policy(&self, id: &str, policy: SleepPolicy) -> Result<SleepPolicy, String> {
        let cleaned = SleepPolicy {
            wake_on_packet: policy.wake_on_packet,
            idle_sleep_mins: policy.idle_sleep_mins.filter(|&m| m > 0),
        };
        let next_map = {
            let mut guard = self.sleep_policies.write().map_err(|_| "policy lock".to_string())?;
            guard.insert(id.to_string(), cleaned.clone());
            guard.clone()
        };
        fs::create_dir_all(&self.sleep_dir).map_err(|e| format!("create sleep dir failed: {e}"))?;
        klyro_core::util::save_json_atomic(&self.sleep_dir.join("policies.json"), &next_map, None)?;
        self.sleep_notify.notify_waiters();
        Ok(cleaned)
    }

    /// Returns all workloads with non-zero workload-level idle auto-sleep timers.
    pub fn all_idle_sleep_mins(&self) -> BTreeMap<String, u32> {
        let Ok(guard) = self.sleep_policies.read() else {
            return BTreeMap::new();
        };
        guard
            .iter()
            .filter_map(|(id, p)| p.idle_sleep_mins.filter(|&m| m > 0).map(|m| (id.clone(), m)))
            .collect()
    }

    /// Returns IDs of all workloads currently marked as sleeping.
    pub fn sleeping_workload_ids(&self, workloads: &std::collections::BTreeMap<String, Workload>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for id in workloads.keys() {
            if self.refresh_entry(id).state == WorkloadState::Sleeping
                || self.read_sleep_meta(id).is_some_and(|m| m.sleeping)
            {
                out.insert(id.clone());
            }
        }
        out
    }

    /// Records network/control-plane activity for idle auto-sleep tracking.
    pub fn touch_activity(&self, id: &str) {
        if let Ok(mut map) = self.last_activity_ms.write() {
            map.insert(id.to_string(), now_unix_ms());
        }
    }

    /// Returns the last recorded activity timestamp (ms) for idle auto-sleep checks.
    pub fn last_activity_ms_for(&self, id: &str) -> u64 {
        self.last_activity_ms
            .read()
            .ok()
            .and_then(|m| m.get(id).copied())
            .unwrap_or(0)
    }

    pub(super) async fn wake_lock_for(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.wake_locks.lock().await;
        map.entry(id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Spawns a background reaper that updates runtime state on VMM exit unless the VM
    /// intentionally entered `WorkloadState::Sleeping`.
    pub(crate) fn spawn_vm_reaper(
        &self,
        id: &str,
        mut child: tokio::process::Child,
        ip: Ipv4Addr,
    ) {
        let runtimes = self.runtimes.clone();
        let pid_file = self.pid_path(id);
        let wid = id.to_string();
        tokio::spawn(async move {
            let status = child.wait().await;
            let _ = fs::remove_file(&pid_file);
            let failed = matches!(status, Ok(s) if !s.success());
            if let Ok(mut map) = runtimes.write() {
                let keep_sleeping = map
                    .get(&wid)
                    .is_some_and(|e| e.state == WorkloadState::Sleeping);
                if !keep_sleeping {
                    map.insert(
                        wid,
                        RuntimeEntry {
                            state: if failed {
                                WorkloadState::Failed
                            } else {
                                WorkloadState::Stopped
                            },
                            pid: None,
                            ip: Some(ip),
                            last_error: None,
                        },
                    );
                }
            }
        });
    }

    /// Tears down VM hypervisor processes, virtiofsd sidecars, TAPs, and PID file.
    pub(crate) async fn stop_vm_runtime(&self, id: &str, vm: &VmWorkload, pid: Option<u32>, force: bool) {
        self.console.detach_vm_serial(id);
        super::systemd::stop_systemd_unit(&super::systemd::vm_scope_unit(id), force).await;
        if let Some(pid) = pid {
            let sig = if force { "-KILL" } else { "-TERM" };
            let _ = Command::new("kill")
                .args([sig, &pid.to_string()])
                .status()
                .await;
            for _ in 0..25 {
                if !process_alive(pid) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            if process_alive(pid) {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status()
                    .await;
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }
        let sock_pattern = format!("/{id}.(ch|qmp).sock");
        let _ = Command::new("pkill")
            .args(["-KILL", "-f", &sock_pattern])
            .status()
            .await;
        self.cleanup_vm_virtiofsd(id).await;
        let tap = tap_name_for(id);
        let _ = Command::new("ip")
            .args(["link", "del", &tap])
            .status()
            .await;
        for idx in 1..=vm.extra_networks.len().max(4) {
            let etap = tap_name_for_nic(id, idx);
            let _ = Command::new("ip")
                .args(["link", "del", &etap])
                .status()
                .await;
        }
        let _ = fs::remove_file(self.pid_path(id));
    }

    /// Puts a running workload to sleep, freeing host RAM & CPU.
    /// For Cloud Hypervisor VMs without incompatible passthrough, snapshots live RAM + device state
    /// to `<data_dir>/sleep/<id>/ram` so `wake` can resume memory state instantly.
    pub async fn sleep_workload(
        &self,
        id: &str,
        workload: &Workload,
    ) -> Result<WorkloadSummary, String> {
        let entry = self.refresh_entry(id);
        if entry.state == WorkloadState::Sleeping {
            let mut summary = self.summary(id, workload)?;
            summary.message = format!("Workload '{id}' is already sleeping.");
            return Ok(summary);
        }
        if entry.state != WorkloadState::Running {
            return Err(format!(
                "workload '{id}' must be running to sleep (currently {})",
                entry.state.as_str()
            ));
        }
        if let Workload::Vm(vm) = workload
            && vm.resources.memory.as_bytes() > MAX_VM_SLEEP_MEMORY_BYTES
        {
            return Err(format!(
                "sleep is disabled for VMs larger than 8 GiB RAM ('{id}' has {})",
                vm.resources.memory
            ));
        }

        if let Ok(mut paused) = self.paused_vms.write() {
            paused.remove(id);
        }

        let slept_at_ms = now_unix_ms();
        let (has_ram_snapshot, note) = match workload {
            Workload::Vm(vm) => {
                let ram_snap = if vm.vmm == VmmKind::CloudHypervisor && vm.resources.pci_passthrough.is_empty() {
                    let ram_dir = self.sleep_ram_dir(id);
                    let _ = fs::remove_dir_all(&ram_dir);
                    if let Err(e) = fs::create_dir_all(&ram_dir) {
                        warn!(workload = id, error = %e, "failed to create sleep ram dir; using disk-only sleep");
                        false
                    } else {
                        let sock = self.vmm.run_dir.join(format!("{id}.ch.sock"));
                        if let Err(e) =
                            ch_api_put(&sock, "/api/v1/vm.pause", &serde_json::Value::Null).await
                        {
                            warn!(workload = id, error = %e, "vm.pause failed; falling back to disk-only sleep");
                            let _ = fs::remove_dir_all(&ram_dir);
                            false
                        } else {
                            let body = serde_json::json!({
                                "destination_url": format!("file://{}", ram_dir.display())
                            });
                            match ch_api_put(&sock, "/api/v1/vm.snapshot", &body).await {
                                Ok(_) => true,
                                Err(e) => {
                                    warn!(workload = id, error = %e, "vm.snapshot failed; falling back to disk-only sleep");
                                    let _ = fs::remove_dir_all(&ram_dir);
                                    false
                                }
                            }
                        }
                    }
                } else {
                    false
                };

                let meta = SleepMeta {
                    sleeping: true,
                    has_ram_snapshot: ram_snap,
                    vmm: Some(vm.vmm),
                    slept_at_ms,
                    note: if ram_snap {
                        "Suspended RAM + disk state (Cloud Hypervisor snapshot)".into()
                    } else {
                        "Suspended to disk (frees all host RAM/CPU)".into()
                    },
                };
                self.write_sleep_meta(id, &meta)?;

                // Mark sleeping BEFORE terminating hypervisor so the background reaper preserves Sleeping.
                self.set_entry(
                    id,
                    RuntimeEntry {
                        state: WorkloadState::Sleeping,
                        pid: None,
                        ip: entry.ip,
                        last_error: None,
                    },
                );
                // Force-kill while paused preserves disk exactly at snapshot point when ram_snap == true;
                // otherwise use normal graceful TERM -> KILL teardown.
                self.stop_vm_runtime(id, vm, entry.pid, ram_snap).await;
                (ram_snap, meta.note)
            }
            Workload::Lxc(_) => {
                let meta = SleepMeta {
                    sleeping: true,
                    has_ram_snapshot: false,
                    vmm: None,
                    slept_at_ms,
                    note: "LXC container stopped for wake-on-demand".into(),
                };
                self.write_sleep_meta(id, &meta)?;
                self.set_entry(
                    id,
                    RuntimeEntry {
                        state: WorkloadState::Sleeping,
                        pid: None,
                        ip: entry.ip,
                        last_error: None,
                    },
                );
                let mut args = plan_lxc_stop(id, &self.lxc_paths);
                let bin = args.remove(0);
                let _ = Command::new(bin).args(args).status().await;
                (false, meta.note)
            }
            Workload::Oci(_) => {
                let meta = SleepMeta {
                    sleeping: true,
                    has_ram_snapshot: false,
                    vmm: None,
                    slept_at_ms,
                    note: "OCI container stopped for wake-on-demand".into(),
                };
                self.write_sleep_meta(id, &meta)?;
                self.set_entry(
                    id,
                    RuntimeEntry {
                        state: WorkloadState::Sleeping,
                        pid: None,
                        ip: entry.ip,
                        last_error: None,
                    },
                );
                let _ = Command::new("ctr")
                    .args([
                        "--namespace",
                        &self.oci_cfg.containerd_namespace,
                        "task",
                        "kill",
                        "--signal",
                        "SIGTERM",
                        id,
                    ])
                    .status()
                    .await;
                let _ = Command::new("ctr")
                    .args([
                        "--namespace",
                        &self.oci_cfg.containerd_namespace,
                        "container",
                        "rm",
                        id,
                    ])
                    .status()
                    .await;
                (false, meta.note)
            }
        };

        let mut summary = self.summary(id, workload)?;
        summary.message = if has_ram_snapshot {
            format!("Put '{id}' to sleep (RAM + disk state saved).")
        } else {
            format!("Put '{id}' to sleep ({note}).")
        };
        self.sleep_notify.notify_waiters();
        info!(workload = id, has_ram_snapshot, "workload entered sleep");
        Ok(summary)
    }
}
