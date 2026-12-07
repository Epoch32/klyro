use super::vm_net::ensure_host_mount_dirs;
use super::{
    RuntimeEntry, WorkloadState, WorkloadSummary, WorkloadSupervisor, process_alive, tap_name_for,
    tap_name_for_nic,
};
use klyro_core::manifest::{DiskBus, VmDisk, Workload};
use klyro_core::types::Identifier;
use klyro_lxc::plan_lxc_stop;
use klyro_sdn::SplitDnsZone;
use klyro_vmm::cloud_init::{
    CloudInitConfig, CloudInitExtraNic, CloudInitNet, build_guest_mounts, write_nocloud_seed_iso,
};
use klyro_vmm::deterministic_mac;
use std::fs::{self, OpenOptions};
use std::process::Stdio;
use tokio::process::Command;
use tracing::info;

impl WorkloadSupervisor {
    pub async fn start(
        &self,
        id: &str,
        workload: &Workload,
        dns_zone: &SplitDnsZone,
        dry_run: bool,
    ) -> Result<WorkloadSummary, String> {
        let mut plan = self.plan(id, workload)?;
        if !plan.dns_name.is_empty() {
            dns_zone.register(&plan.dns_name, plan.ip);
        }

        if dry_run {
            let mut summary = self.summary(id, workload)?;
            summary.message = format!("Dry run: would execute `{}`", plan.command_line());
            return Ok(summary);
        }

        let current = self.refresh_entry(id);
        if current.state == WorkloadState::Running {
            let mut summary = self.summary(id, workload)?;
            summary.message = format!("Workload '{id}' is already running.");
            return Ok(summary);
        }

        fs::create_dir_all(&self.pids_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.logs_dir).map_err(|e| e.to_string())?;

        if let Workload::Lxc(lxc) = workload {
            ensure_host_mount_dirs(&lxc.mounts)?;
            klyro_sdn::ensure_sdn_bridge(&plan.bridge, plan.gateway, plan.prefix_len).await?;
            for nic in &plan.extra_nics {
                klyro_sdn::ensure_sdn_bridge(&nic.bridge, nic.gateway, nic.prefix_len).await?;
            }
            if !self.dns_resolv_conf.exists() {
                if let Some(parent) = self.dns_resolv_conf.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(
                    &self.dns_resolv_conf,
                    format!(
                        "# Managed by Klyro SDN\nsearch klyro vm.klyro lxc.klyro oci.klyro\nnameserver {}\n",
                        plan.gateway
                    ),
                );
            }
            let lxc_dir = self.lxc_paths.lxc_root.join(id);
            let rootfs_dir = lxc_dir.join("rootfs");
            fs::create_dir_all(&rootfs_dir).map_err(|e| e.to_string())?;
            let rootfs_empty = fs::read_dir(&rootfs_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(true);
            if rootfs_empty {
                let tpl = lxc.template.trim();
                let img_root = std::path::Path::new(&self.vmm.images_dir);
                let candidates = [
                    img_root.join(tpl),
                    img_root.join(format!("{tpl}.tar.xz")),
                    img_root.join(format!("{tpl}.tar.gz")),
                ];
                let Some(tarball) = candidates.into_iter().find(|p| p.is_file()) else {
                    return Err(format!(
                        "LXC template '{tpl}' not found in {} — pull it in Storage & Images first",
                        self.vmm.images_dir
                    ));
                };
                let st = Command::new("tar")
                    .args(["-xpf"])
                    .arg(&tarball)
                    .arg("-C")
                    .arg(&rootfs_dir)
                    .status()
                    .await
                    .map_err(|e| format!("failed to extract LXC template: {e}"))?;
                if !st.success() {
                    return Err(format!("tar extraction of LXC template exited with {st}"));
                }
            }
            fs::write(lxc_dir.join("config"), &plan.config_preview).map_err(|e| e.to_string())?;
        }
        if let Workload::Oci(oci) = workload {
            ensure_host_mount_dirs(&oci.mounts)?;
        }
        if let Workload::Vm(vm) = workload {
            ensure_host_mount_dirs(&vm.mounts)?;
            let _ = fs::create_dir_all(&self.vmm.run_dir);
            let _ = fs::create_dir_all(&self.disks_dir);

            // 1. Resolve base image & provision an isolated per-VM raw disk (or sparse disk + ISO CD-ROM)
            let (vm_disk, install_iso) = self.prepare_vm_root_disk(id, &vm.image).await?;
            let mut patched_vm = vm.clone();
            patched_vm.image = vm_disk.display().to_string();
            if let Some(iso_path) = install_iso
                && let Ok(iso_id) = Identifier::parse("install_iso")
            {
                patched_vm.disks.push(VmDisk {
                    name: iso_id,
                    source: iso_path.display().to_string(),
                    size: None,
                    bus: DiskBus::VirtioBlk,
                });
            }

            // 1b. If cloud-init is configured OR mounts / extra NICs are attached, render a NoCloud
            //     `cidata` ISO so Linux guests configure users, multi-NIC networking, and shared folders.
            let mut ci_cfg = vm
                .cloud_init
                .as_ref()
                .map(CloudInitConfig::from_manifest_map)
                .unwrap_or_default();
            ci_cfg.guest_mounts = build_guest_mounts(vm.vmm, &vm.mounts);
            if ci_cfg.is_active() || !plan.extra_nics.is_empty() {
                let seed_iso = self.disks_dir.join(format!("{id}-cidata.iso"));
                let ci_net = CloudInitNet {
                    mac_address: deterministic_mac(id),
                    ip: plan.ip,
                    prefix_len: plan.prefix_len,
                    gateway: plan.gateway,
                    search_domains: vec![
                        "klyro".into(),
                        "vm.klyro".into(),
                        "lxc.klyro".into(),
                        "oci.klyro".into(),
                    ],
                    extra_nics: plan
                        .extra_nics
                        .iter()
                        .map(|n| CloudInitExtraNic {
                            mac_address: n.mac.clone(),
                            ip: n.ip,
                            prefix_len: n.prefix_len,
                        })
                        .collect(),
                };
                write_nocloud_seed_iso(&seed_iso, id, &ci_cfg, &ci_net)
                    .map_err(|e| format!("failed to build cloud-init seed ISO: {e}"))?;
                if let Ok(cidata_id) = Identifier::parse("cidata") {
                    patched_vm.disks.push(VmDisk {
                        name: cidata_id,
                        source: seed_iso.display().to_string(),
                        size: None,
                        bus: DiskBus::VirtioBlk,
                    });
                }
            }

            let tap = tap_name_for(id);
            let extra_taps: Vec<String> = plan.extra_nics.iter().map(|n| n.tap.clone()).collect();
            let launch = self
                .vmm
                .plan_launch_with_nics(id, &patched_vm, &tap, &extra_taps)
                .map_err(|e| e.to_string())?;

            // 2. Ensure no orphaned hypervisor or virtiofsd from a prior run holds this VM's sockets
            let sock_pattern = format!("/{id}.(ch|qmp).sock");
            let _ = Command::new("pkill")
                .args(["-KILL", "-f", &sock_pattern])
                .status()
                .await;
            self.cleanup_vm_virtiofsd(id).await;
            let _ = fs::remove_file(&launch.control_socket);
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.serial.sock")));
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.vnc.sock")));
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.console.log")));
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.serial.log")));

            // 3. Ensure SDN/VLAN bridges, TAP devices, and virtiofsd sidecars exist on the host
            self.ensure_vm_tap(&tap, &plan.bridge, plan.gateway, plan.prefix_len)
                .await?;
            for nic in &plan.extra_nics {
                self.ensure_vm_tap(&nic.tap, &nic.bridge, nic.gateway, nic.prefix_len)
                    .await?;
            }
            self.spawn_vm_virtiofsd(id, &patched_vm).await?;

            plan.binary = launch.binary;
            plan.args = launch.args;
        }

        let log_file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&plan.log_path)
            .map_err(|e| e.to_string())?;
        let stderr_file = log_file.try_clone().map_err(|e| e.to_string())?;

        let mut cmd = Command::new(&plan.binary);
        cmd.args(&plan.args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(stderr_file));

        match workload {
            Workload::Vm(_) => {
                let mut child = cmd
                    .spawn()
                    .map_err(|e| format!("failed to launch '{}': {e}", plan.binary))?;

                // Immediately attach the persistent serial hub to ttyS0 so millisecond-0 UEFI,
                // GRUB, and Linux kernel boot output is captured into scrollback & Live Logs.
                let serial_sock = self.vmm.run_dir.join(format!("{id}.serial.sock"));
                self.console
                    .attach_vm_serial(id, serial_sock, plan.log_path.clone());

                // Give the hypervisor a brief moment to initialize and catch immediate startup errors
                // (missing firmware, bad disk format, TAP permission failure, etc.) instead of falsely
                // reporting "Started".
                tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                if let Ok(Some(exit_status)) = child.try_wait() {
                    self.console.detach_vm_serial(id);
                    let tail = self.tail_logs(id, 15).unwrap_or_default();
                    let detail = if tail.trim().is_empty() {
                        format!("'{}' exited immediately ({exit_status})", plan.binary)
                    } else {
                        format!(
                            "'{}' exited immediately ({exit_status}): {}",
                            plan.binary,
                            tail.trim()
                        )
                    };
                    let _ = fs::remove_file(self.pid_path(id));
                    self.set_entry(
                        id,
                        RuntimeEntry {
                            state: WorkloadState::Failed,
                            pid: None,
                            ip: Some(plan.ip),
                            last_error: Some(detail.clone()),
                        },
                    );
                    return Err(detail);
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

                // Reap the child process cleanly when it eventually exits so no zombie remains.
                let runtimes = self.runtimes.clone();
                let pid_file = self.pid_path(id);
                let wid = id.to_string();
                let ip = plan.ip;
                tokio::spawn(async move {
                    let status = child.wait().await;
                    let _ = fs::remove_file(&pid_file);
                    let failed = matches!(status, Ok(s) if !s.success());
                    if let Ok(mut map) = runtimes.write() {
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
                });

                info!(workload = id, pid, binary = %plan.binary, "started VM workload");
            }
            Workload::Lxc(_) | Workload::Oci(_) => {
                let status = cmd
                    .status()
                    .await
                    .map_err(|e| format!("failed to execute '{}': {e}", plan.binary))?;
                if !status.success() {
                    let msg = format!("'{}' exited with status {}", plan.binary, status);
                    self.set_entry(
                        id,
                        RuntimeEntry {
                            state: WorkloadState::Failed,
                            pid: None,
                            ip: Some(plan.ip),
                            last_error: Some(msg.clone()),
                        },
                    );
                    return Err(msg);
                }
                self.set_entry(
                    id,
                    RuntimeEntry {
                        state: WorkloadState::Running,
                        pid: None,
                        ip: Some(plan.ip),
                        last_error: None,
                    },
                );
                info!(workload = id, binary = %plan.binary, "started container workload");
            }
            Workload::Kubernetes(_) => unreachable!(),
        }

        let mut summary = self.summary(id, workload)?;
        summary.message = format!("Started '{}' ({})", id, plan.kind);
        Ok(summary)
    }

    pub async fn stop(
        &self,
        id: &str,
        workload: &Workload,
        force: bool,
    ) -> Result<WorkloadSummary, String> {
        let entry = self.refresh_entry(id);

        match workload {
            Workload::Vm(vm) => {
                self.console.detach_vm_serial(id);
                if let Some(pid) = entry.pid {
                    let sig = if force { "-KILL" } else { "-TERM" };
                    let _ = Command::new("kill")
                        .args([sig, &pid.to_string()])
                        .status()
                        .await;
                    // Wait up to 2.5s for the hypervisor to exit and release its TAP fd, then SIGKILL.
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
                // Reap any orphaned hypervisor process still bound to this VM's API/QMP socket.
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
            Workload::Lxc(_) => {
                let mut args = plan_lxc_stop(id, &self.lxc_paths);
                let bin = args.remove(0);
                if force {
                    args.push("-k".into());
                }
                let _ = Command::new(bin).args(args).status().await;
            }
            Workload::Oci(_) => {
                let sig = if force { "SIGKILL" } else { "SIGTERM" };
                let _ = Command::new("ctr")
                    .args([
                        "--namespace",
                        &self.oci_cfg.containerd_namespace,
                        "task",
                        "kill",
                        "--signal",
                        sig,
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
            }
            Workload::Kubernetes(_) => {
                return Err("kubernetes workload runtime is currently deferred".into());
            }
        }

        self.set_entry(
            id,
            RuntimeEntry {
                state: WorkloadState::Stopped,
                pid: None,
                ip: entry.ip,
                last_error: None,
            },
        );
        let mut summary = self.summary(id, workload)?;
        summary.message = format!("Stopped '{id}'.");
        Ok(summary)
    }

    pub fn tail_logs(&self, id: &str, tail_lines: usize) -> Result<String, String> {
        let mut combined = String::new();
        let path = self.logs_dir.join(format!("{id}.log"));
        if path.exists()
            && let Ok(content) = fs::read_to_string(&path)
            && !content.trim().is_empty()
        {
            combined.push_str(&content);
        }
        for extra_name in [format!("{id}.console.log"), format!("{id}.serial.log")] {
            let serial_path = self.vmm.run_dir.join(extra_name);
            if serial_path.exists()
                && let Ok(serial) = fs::read_to_string(&serial_path)
                && !serial.trim().is_empty()
            {
                if !combined.is_empty() {
                    combined.push_str("\n--- Guest Console ---\n");
                }
                combined.push_str(&serial);
            }
        }
        if combined.is_empty() || tail_lines == 0 {
            return Ok(combined);
        }
        let lines: Vec<&str> = combined.lines().collect();
        let start = lines.len().saturating_sub(tail_lines);
        Ok(lines[start..].join("\n"))
    }

}
