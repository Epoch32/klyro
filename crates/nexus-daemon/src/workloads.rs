use crate::system::ConsoleManager;
use nexus_container::{OciHostConfig, plan_oci_launch};
use nexus_core::manifest::{DiskBus, VmDisk, VmmKind, Workload};
use nexus_core::types::Identifier;
use nexus_lxc::{LxcHostPaths, LxcNetConfig, plan_lxc_start, plan_lxc_stop, render_lxc_config};
use nexus_sdn::{Ipam, SplitDnsZone};
use nexus_vmm::cloud_init::{CloudInitConfig, CloudInitNet, write_nocloud_seed_iso};
use nexus_vmm::{DualVmmDriver, deterministic_mac};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use tokio::process::Command;
use tracing::info;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadState {
    Stopped,
    Running,
    Failed,
}

impl WorkloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
struct RuntimeEntry {
    state: WorkloadState,
    pid: Option<u32>,
    ip: Option<Ipv4Addr>,
    last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkloadPlan {
    pub kind: String,
    pub vcpus: u32,
    pub memory_bytes: u64,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub dns_name: String,
    pub binary: String,
    pub args: Vec<String>,
    pub config_preview: String,
    pub log_path: PathBuf,
}

impl WorkloadPlan {
    pub fn command_line(&self) -> String {
        if self.args.is_empty() {
            self.binary.clone()
        } else {
            format!("{} {}", self.binary, self.args.join(" "))
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkloadSummary {
    pub id: String,
    pub kind: String,
    pub state: WorkloadState,
    pub pid: u32,
    pub ip: String,
    pub dns_name: String,
    pub vcpus: u32,
    pub memory_bytes: u64,
    pub command_line: String,
    pub config_preview: String,
    pub log_path: String,
    pub message: String,
}

#[derive(Clone)]
pub struct WorkloadSupervisor {
    pids_dir: PathBuf,
    logs_dir: PathBuf,
    disks_dir: PathBuf,
    vmm: Arc<DualVmmDriver>,
    lxc_paths: LxcHostPaths,
    oci_cfg: OciHostConfig,
    ipam: Ipam,
    console: ConsoleManager,
    runtimes: Arc<RwLock<BTreeMap<String, RuntimeEntry>>>,
}

impl WorkloadSupervisor {
    pub fn ipam(&self) -> &Ipam {
        &self.ipam
    }

    pub fn logs_dir(&self) -> &Path {
        &self.logs_dir
    }

    pub fn new(data_dir: &Path, console: ConsoleManager) -> Self {
        let pids_dir = data_dir.join("run").join("pids");
        let logs_dir = data_dir.join("logs");
        let disks_dir = data_dir.join("disks");
        let vmm_dir = data_dir.join("run").join("vmm");
        let images_dir = data_dir.join("images").display().to_string();
        let lxc_paths = LxcHostPaths {
            lxc_root: data_dir.join("lxc"),
            ..LxcHostPaths::default()
        };
        let ipam = Ipam::default();
        let _ = ipam.register_network("sdn.default", "10.88.0.0/24");

        let mut initial = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&pids_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("pid") {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Ok(raw) = fs::read_to_string(&path)
                    && let Ok(pid) = raw.trim().parse::<u32>()
                    && process_alive(pid)
                {
                    initial.insert(
                        id.to_string(),
                        RuntimeEntry {
                            state: WorkloadState::Running,
                            pid: Some(pid),
                            ip: None,
                            last_error: None,
                        },
                    );
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }

        Self {
            pids_dir,
            logs_dir,
            disks_dir,
            vmm: Arc::new(DualVmmDriver::new(vmm_dir, images_dir)),
            lxc_paths,
            oci_cfg: OciHostConfig::default(),
            ipam,
            console,
            runtimes: Arc::new(RwLock::new(initial)),
        }
    }

    pub fn allocate_ip(&self, id: &str, network: &str) -> (Ipv4Addr, u8, Ipv4Addr) {
        if let Ok(alloc) = self.ipam.allocate(network, id) {
            return alloc;
        }
        // Auto-register unknown SDN networks with a clean private /24 fallback.
        let _ = self.ipam.register_network(network, "10.88.0.0/24");
        self.ipam
            .allocate(network, id)
            .unwrap_or((Ipv4Addr::new(10, 88, 0, 2), 24, Ipv4Addr::new(10, 88, 0, 1)))
    }

    pub fn plan(&self, id: &str, workload: &Workload) -> Result<WorkloadPlan, String> {
        let log_path = self.logs_dir.join(format!("{id}.log"));
        let dns_name = workload
            .dns_name()
            .map(|d| d.as_str().to_string())
            .unwrap_or_default();

        match workload {
            Workload::Vm(vm) => {
                let (ip, prefix_len, gateway) = self.allocate_ip(id, vm.network.as_str());
                let tap = tap_name_for(id);
                let launch = self
                    .vmm
                    .plan_launch(id, vm, &tap)
                    .map_err(|e| e.to_string())?;
                let kind = match vm.vmm {
                    VmmKind::CloudHypervisor => "vm (cloud-hypervisor)",
                    VmmKind::Qemu => "vm (qemu)",
                };
                Ok(WorkloadPlan {
                    kind: kind.into(),
                    vcpus: vm.resources.vcpus,
                    memory_bytes: vm.resources.memory.as_bytes(),
                    ip,
                    prefix_len,
                    gateway,
                    dns_name,
                    binary: launch.binary,
                    args: launch.args,
                    config_preview: format!(
                        "socket={}\ntap={}\nip={}/{}\n",
                        launch.control_socket.display(),
                        launch.tap_name,
                        ip,
                        prefix_len
                    ),
                    log_path,
                })
            }
            Workload::Lxc(lxc) => {
                let (ip, prefix_len, gateway) = self.allocate_ip(id, lxc.network.as_str());
                let net = LxcNetConfig {
                    bridge: "nxbr0".into(),
                    ip,
                    prefix_len,
                    gateway,
                };
                let config_preview =
                    render_lxc_config(id, lxc, &net, &self.lxc_paths).map_err(|e| e.to_string())?;
                let mut start_cmd = plan_lxc_start(id, &self.lxc_paths);
                let binary = start_cmd.remove(0);
                Ok(WorkloadPlan {
                    kind: "lxc".into(),
                    vcpus: lxc.resources.vcpus,
                    memory_bytes: lxc.resources.memory.as_bytes(),
                    ip,
                    prefix_len,
                    gateway,
                    dns_name,
                    binary,
                    args: start_cmd,
                    config_preview,
                    log_path,
                })
            }
            Workload::Oci(oci) => {
                let (ip, prefix_len, gateway) = self.allocate_ip(id, oci.network.as_str());
                let launch = plan_oci_launch(id, oci, &self.oci_cfg).map_err(|e| e.to_string())?;
                Ok(WorkloadPlan {
                    kind: "oci".into(),
                    vcpus: oci.resources.vcpus,
                    memory_bytes: oci.resources.memory.as_bytes(),
                    ip,
                    prefix_len,
                    gateway,
                    dns_name,
                    binary: launch.binary,
                    args: launch.args,
                    config_preview: format!(
                        "image={}\nruntime={}\nnamespace={}\n",
                        oci.image, self.oci_cfg.oci_runtime, self.oci_cfg.containerd_namespace
                    ),
                    log_path,
                })
            }
            Workload::Kubernetes(_) => {
                Err("kubernetes workload runtime is currently deferred".into())
            }
        }
    }

    pub fn summary(&self, id: &str, workload: &Workload) -> Result<WorkloadSummary, String> {
        let plan = self.plan(id, workload)?;
        let entry = self.refresh_entry(id);
        Ok(WorkloadSummary {
            id: id.to_string(),
            kind: plan.kind.clone(),
            state: entry.state,
            pid: entry.pid.unwrap_or(0),
            ip: entry.ip.unwrap_or(plan.ip).to_string(),
            dns_name: plan.dns_name.clone(),
            vcpus: plan.vcpus,
            memory_bytes: plan.memory_bytes,
            command_line: plan.command_line(),
            config_preview: plan.config_preview,
            log_path: plan.log_path.display().to_string(),
            message: entry.last_error.unwrap_or_default(),
        })
    }

    pub fn list(&self, workloads: &BTreeMap<String, Workload>) -> Vec<WorkloadSummary> {
        let mut out = Vec::with_capacity(workloads.len());
        for (id, wk) in workloads {
            match self.summary(id, wk) {
                Ok(s) => out.push(s),
                Err(err) => out.push(WorkloadSummary {
                    id: id.clone(),
                    kind: "unsupported".into(),
                    state: WorkloadState::Stopped,
                    pid: 0,
                    ip: String::new(),
                    dns_name: String::new(),
                    vcpus: 0,
                    memory_bytes: 0,
                    command_line: String::new(),
                    config_preview: String::new(),
                    log_path: String::new(),
                    message: err,
                }),
            }
        }
        out
    }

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

        if let Workload::Lxc(_) = workload {
            let lxc_dir = self.lxc_paths.lxc_root.join(id);
            fs::create_dir_all(&lxc_dir).map_err(|e| e.to_string())?;
            fs::write(lxc_dir.join("config"), &plan.config_preview).map_err(|e| e.to_string())?;
        }
        if let Workload::Vm(vm) = workload {
            let _ = fs::create_dir_all(&self.vmm.run_dir);
            let _ = fs::create_dir_all(&self.disks_dir);

            // 1. Resolve base image & provision an isolated per-VM raw disk so the base template
            //    is never mutated and Cloud Hypervisor / QEMU always receive a valid writable image.
            let vm_disk = self.prepare_vm_root_disk(id, &vm.image).await?;
            let mut patched_vm = vm.clone();
            patched_vm.image = vm_disk.display().to_string();

            // 1b. If cloud-init is configured, render a NoCloud ISO 9660 + Joliet `cidata` seed
            //     image and attach it read-only so Debian/Ubuntu/Alpine cloud images configure
            //     users, passwords, SSH keys, static SDN IP, packages, and runcmd automatically.
            if let Some(ci_map) = &vm.cloud_init {
                let ci_cfg = CloudInitConfig::from_manifest_map(ci_map);
                if ci_cfg.is_active() {
                    let seed_iso = self.disks_dir.join(format!("{id}-cidata.iso"));
                    let ci_net = CloudInitNet {
                        mac_address: deterministic_mac(id),
                        ip: plan.ip,
                        prefix_len: plan.prefix_len,
                        gateway: plan.gateway,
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
            }

            let tap = tap_name_for(id);
            let launch = self
                .vmm
                .plan_launch(id, &patched_vm, &tap)
                .map_err(|e| e.to_string())?;

            // 2. Ensure no orphaned hypervisor from a prior run is still holding this VM's TAP/socket
            let sock_pattern = format!("/{id}.(ch|qmp).sock");
            let _ = Command::new("pkill")
                .args(["-KILL", "-f", &sock_pattern])
                .status()
                .await;
            let _ = fs::remove_file(&launch.control_socket);
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.serial.sock")));
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.console.log")));
            let _ = fs::remove_file(self.vmm.run_dir.join(format!("{id}.serial.log")));

            // 3. Ensure SDN bridge (nxbr0) and TAP device exist on the host
            self.ensure_vm_tap(&tap, plan.gateway, plan.prefix_len)
                .await?;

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
            Workload::Vm(_) => {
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
                let tap = tap_name_for(id);
                let _ = Command::new("ip")
                    .args(["link", "del", &tap])
                    .status()
                    .await;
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

    async fn prepare_vm_root_disk(&self, id: &str, image_ref: &str) -> Result<PathBuf, String> {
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

        let resolved = nexus_vmm::storage::resolve_disk_source(image_ref, &self.vmm.images_dir)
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

    async fn ensure_vm_tap(
        &self,
        tap: &str,
        gateway: Ipv4Addr,
        prefix_len: u8,
    ) -> Result<(), String> {
        let bridge = "nxbr0";
        let subnet_mask = !0u32 << (32 - prefix_len);
        let subnet_net = Ipv4Addr::from(u32::from(gateway) & subnet_mask);
        let subnet_cidr = format!("{subnet_net}/{prefix_len}");
        let script = format!(
            "set -e; \
             ip link show {bridge} >/dev/null 2>&1 || (ip link add name {bridge} type bridge && ip addr add {gateway}/{prefix_len} dev {bridge} && ip link set {bridge} up); \
             ip link del {tap} >/dev/null 2>&1 || true; \
             ip tuntap add dev {tap} mode tap && ip link set {tap} master {bridge} && ip link set {tap} up; \
             sysctl -qw net.ipv4.ip_forward=1 || true; \
             if command -v nft >/dev/null 2>&1; then \
               nft list table ip nexus_nat >/dev/null 2>&1 || (nft add table ip nexus_nat && nft 'add chain ip nexus_nat postrouting {{ type nat hook postrouting priority srcnat; policy accept; }}' && nft add rule ip nexus_nat postrouting ip saddr {subnet_cidr} oifname != \"{bridge}\" masquerade); \
             fi"
        );
        let out = Command::new("sh")
            .args(["-c", &script])
            .output()
            .await
            .map_err(|e| format!("failed to configure VM TAP '{tap}': {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "failed to set up SDN bridge '{bridge}' / TAP '{tap}': {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    }

    fn pid_path(&self, id: &str) -> PathBuf {
        self.pids_dir.join(format!("{id}.pid"))
    }

    fn set_entry(&self, id: &str, entry: RuntimeEntry) {
        if let Ok(mut map) = self.runtimes.write() {
            map.insert(id.to_string(), entry);
        }
    }

    fn refresh_entry(&self, id: &str) -> RuntimeEntry {
        let mut map = self.runtimes.write().unwrap();
        let entry = map.entry(id.to_string()).or_insert(RuntimeEntry {
            state: WorkloadState::Stopped,
            pid: None,
            ip: None,
            last_error: None,
        });
        if entry.state == WorkloadState::Running
            && let Some(pid) = entry.pid
            && !process_alive(pid)
        {
            entry.state = WorkloadState::Stopped;
            entry.pid = None;
            let _ = fs::remove_file(self.pid_path(id));
        }
        entry.clone()
    }
}

fn process_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn tap_name_for(id: &str) -> String {
    let mut hash = 0x811c_9dc5_u32;
    for b in id.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("nxtap{:08x}", hash)
}
