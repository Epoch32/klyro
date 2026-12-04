use nexus_container::{OciHostConfig, plan_oci_launch};
use nexus_core::manifest::{VmmKind, Workload};
use nexus_lxc::{LxcHostPaths, LxcNetConfig, plan_lxc_start, plan_lxc_stop, render_lxc_config};
use nexus_sdn::{Ipam, SplitDnsZone};
use nexus_vmm::DualVmmDriver;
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
    vmm: Arc<DualVmmDriver>,
    lxc_paths: LxcHostPaths,
    oci_cfg: OciHostConfig,
    ipam: Ipam,
    runtimes: Arc<RwLock<BTreeMap<String, RuntimeEntry>>>,
}

impl WorkloadSupervisor {
    pub fn new(data_dir: &Path) -> Self {
        let pids_dir = data_dir.join("run").join("pids");
        let logs_dir = data_dir.join("logs");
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
            vmm: Arc::new(DualVmmDriver::new(vmm_dir, images_dir)),
            lxc_paths,
            oci_cfg: OciHostConfig::default(),
            ipam,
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
        let plan = self.plan(id, workload)?;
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
        if let Workload::Vm(_) = workload {
            let _ = fs::create_dir_all(&self.vmm.run_dir);
        }

        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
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
                let child = cmd
                    .spawn()
                    .map_err(|e| format!("failed to launch '{}': {e}", plan.binary))?;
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
                info!(workload = id, pid, binary = %plan.binary, "started detached VM workload");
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
                if let Some(pid) = entry.pid {
                    let sig = if force { "-KILL" } else { "-TERM" };
                    let _ = Command::new("kill")
                        .args([sig, &pid.to_string()])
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
        let path = self.logs_dir.join(format!("{id}.log"));
        if !path.exists() {
            return Ok(String::new());
        }
        let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        if tail_lines == 0 {
            return Ok(content);
        }
        let lines: Vec<&str> = content.lines().collect();
        let start = lines.len().saturating_sub(tail_lines);
        Ok(lines[start..].join("\n"))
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
