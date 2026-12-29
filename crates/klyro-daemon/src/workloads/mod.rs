mod disk_hotplug;
mod hotplug;
mod lifecycle;
pub mod live_state;
pub mod metrics;
pub mod sleep;
mod sleep_restore;
pub(crate) mod systemd;
mod vm_net;

pub use metrics::{WorkloadMetricSample, WorkloadMetricsSnapshot};
pub(crate) use vm_net::{fnv1a_32, process_alive, tap_name_for, tap_name_for_nic};

use crate::system::ConsoleManager;
use crate::system::router::{VlanBridgeConfig, vlan_sdn_network_name};
use klyro_container::{OciHostConfig, plan_oci_launch};
use klyro_core::manifest::{VmmKind, Workload};
use klyro_core::types::NetworkRef;
use klyro_lxc::{LxcExtraNic, LxcHostPaths, LxcNetConfig, plan_lxc_start, render_lxc_config};
use klyro_sdn::Ipam;
use klyro_vmm::{DualVmmDriver, deterministic_mac_indexed};
use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadState {
    Stopped,
    Sleeping,
    Running,
    Failed,
}

impl WorkloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Sleeping => "sleeping",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RuntimeEntry {
    pub(crate) state: WorkloadState,
    pub(crate) pid: Option<u32>,
    pub(crate) ip: Option<Ipv4Addr>,
    pub(crate) last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlannedNic {
    pub network: String,
    pub bridge: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub tap: String,
    pub mac: String,
}

#[derive(Debug, Clone)]
pub struct WorkloadPlan {
    pub kind: String,
    pub vcpus: u32,
    pub memory_bytes: u64,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub bridge: String,
    pub extra_nics: Vec<PlannedNic>,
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
    pub image: Option<String>,
    pub network: Option<String>,
    pub command_line: String,
    pub config_preview: String,
    pub log_path: String,
    pub message: String,
    pub sleeping: bool,
    pub slept_at_ms: Option<u64>,
}

#[derive(Clone)]
pub struct WorkloadSupervisor {
    pub(crate) pids_dir: PathBuf,
    pub(crate) logs_dir: PathBuf,
    pub(crate) disks_dir: PathBuf,
    pub(crate) sleep_dir: PathBuf,
    pub(crate) dns_resolv_conf: PathBuf,
    pub(crate) vmm: Arc<DualVmmDriver>,
    pub(crate) lxc_paths: LxcHostPaths,
    pub(crate) oci_cfg: OciHostConfig,
    pub(crate) ipam: Ipam,
    pub(crate) network_bridges: Arc<RwLock<BTreeMap<String, String>>>,
    pub(crate) console: ConsoleManager,
    pub(crate) runtimes: Arc<RwLock<BTreeMap<String, RuntimeEntry>>>,
    pub(crate) paused_vms: Arc<RwLock<std::collections::BTreeSet<String>>>,
    pub(crate) wake_locks: Arc<tokio::sync::Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    pub(crate) last_activity_ms: Arc<RwLock<BTreeMap<String, u64>>>,
    pub(crate) sleep_policies: Arc<RwLock<BTreeMap<String, sleep::SleepPolicy>>>,
    pub(crate) sleep_notify: Arc<tokio::sync::Notify>,
    pub(crate) metrics: metrics::WorkloadMetricsStore,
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
        let sleep_dir = data_dir.join("sleep");
        let dns_resolv_conf = data_dir.join("run").join("dns").join("resolv.conf");
        let vmm_dir = data_dir.join("run").join("vmm");
        let images_dir = data_dir.join("images").display().to_string();
        let lxc_paths = LxcHostPaths {
            lxc_root: data_dir.join("lxc"),
            ..LxcHostPaths::default()
        };
        let ipam = Ipam::open(data_dir.join("ipam.json"));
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
        if let Ok(entries) = fs::read_dir(&sleep_dir) {
            for entry in entries.flatten() {
                let Some(id) = entry.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if initial.contains_key(&id) {
                    continue;
                }
                if let Some(meta) = sleep::read_sleep_meta_at(&sleep_dir, &id)
                    && meta.sleeping
                {
                    initial.insert(
                        id,
                        RuntimeEntry {
                            state: WorkloadState::Sleeping,
                            pid: None,
                            ip: None,
                            last_error: None,
                        },
                    );
                }
            }
        }

        let loaded_policies = sleep::load_sleep_policies(&sleep_dir);

        Self {
            pids_dir,
            logs_dir,
            disks_dir,
            sleep_dir,
            dns_resolv_conf,
            vmm: Arc::new(DualVmmDriver::new(vmm_dir, images_dir)),
            lxc_paths,
            oci_cfg: OciHostConfig::default(),
            ipam,
            network_bridges: Arc::new(RwLock::new(BTreeMap::new())),
            console,
            runtimes: Arc::new(RwLock::new(initial)),
            paused_vms: Arc::new(RwLock::new(std::collections::BTreeSet::new())),
            wake_locks: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            last_activity_ms: Arc::new(RwLock::new(BTreeMap::new())),
            sleep_policies: Arc::new(RwLock::new(loaded_policies)),
            sleep_notify: Arc::new(tokio::sync::Notify::new()),
            metrics: metrics::WorkloadMetricsStore::default(),
        }
    }

    pub fn latest_metrics(&self, id: &str) -> Option<WorkloadMetricSample> {
        self.metrics.latest(id)
    }

    pub fn sample_metrics(&self, id: &str, workload: &Workload) -> WorkloadMetricsSnapshot {
        let entry = self.refresh_entry(id);
        let pid = (entry.state == WorkloadState::Running)
            .then_some(entry.pid)
            .flatten();
        let mut ifaces = Vec::new();
        if matches!(workload, Workload::Vm(_)) {
            ifaces.push(tap_name_for(id));
            for idx in 1..=workload.extra_networks().len() {
                ifaces.push(tap_name_for_nic(id, idx));
            }
        }
        self.metrics.sample(id, pid, &ifaces)
    }

    pub fn bridge_for_network(&self, network: &str) -> String {
        self.network_bridges
            .read()
            .expect("net bridges lock")
            .get(network)
            .cloned()
            .unwrap_or_else(|| "nxbr0".into())
    }

    /// Synchronizes router-managed VLAN/isolated bridges into IPAM (`sdn.<bridge>`) so VMs and
    /// LXC containers can attach directly to them from the workload network picker.
    pub fn sync_vlan_bridges(&self, vlans: &[VlanBridgeConfig]) {
        let mut guard = self.network_bridges.write().expect("net bridges lock");
        let prev_keys: Vec<String> = guard.keys().cloned().collect();
        let mut next_map = BTreeMap::new();
        for v in vlans.iter().filter(|v| v.enabled) {
            let sdn_name = vlan_sdn_network_name(&v.bridge_name);
            if self.ipam.register_network(&sdn_name, &v.cidr).is_ok() {
                next_map.insert(sdn_name, v.bridge_name.clone());
            }
        }
        for old in prev_keys {
            if !next_map.contains_key(&old) {
                self.ipam.remove_network(&old);
            }
        }
        *guard = next_map;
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

    fn plan_extra_nics(
        &self,
        id: &str,
        primary_net: &str,
        extra_networks: &[NetworkRef],
        with_tap_mac: bool,
    ) -> Vec<PlannedNic> {
        let mut seen = vec![primary_net];
        let mut extra_nics = Vec::new();
        for net_ref in extra_networks {
            let net_name = net_ref.as_str();
            if seen.contains(&net_name) {
                continue;
            }
            seen.push(net_name);
            let nic_idx = extra_nics.len() + 1;
            let owner = format!("{id}:nic{nic_idx}");
            let (ip, prefix_len, gateway) = self.allocate_ip(&owner, net_name);
            let bridge = self.bridge_for_network(net_name);
            let (tap, mac) = if with_tap_mac {
                (
                    tap_name_for_nic(id, nic_idx),
                    deterministic_mac_indexed(id, nic_idx),
                )
            } else {
                (String::new(), String::new())
            };
            extra_nics.push(PlannedNic {
                network: net_name.to_string(),
                bridge,
                ip,
                prefix_len,
                gateway,
                tap,
                mac,
            });
        }
        extra_nics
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
                let bridge = self.bridge_for_network(vm.network.as_str());
                let tap = tap_name_for(id);
                let extra_nics =
                    self.plan_extra_nics(id, vm.network.as_str(), &vm.extra_networks, true);
                let extra_taps: Vec<String> = extra_nics.iter().map(|n| n.tap.clone()).collect();
                let launch = self
                    .vmm
                    .plan_launch_with_nics(id, vm, &tap, &extra_taps)
                    .map_err(|e| e.to_string())?;
                let kind = match vm.vmm {
                    VmmKind::CloudHypervisor => "vm (cloud-hypervisor)",
                    VmmKind::Qemu => "vm (qemu)",
                };
                let mut preview = format!(
                    "socket={}\ntap0={}\nbridge0={}\nip0={}/{}\n",
                    launch.control_socket.display(),
                    launch.tap_name,
                    bridge,
                    ip,
                    prefix_len
                );
                for (idx, nic) in extra_nics.iter().enumerate() {
                    let n = idx + 1;
                    preview.push_str(&format!(
                        "tap{n}={}\nbridge{n}={}\nip{n}={}/{}\n",
                        nic.tap, nic.bridge, nic.ip, nic.prefix_len
                    ));
                }
                Ok(WorkloadPlan {
                    kind: kind.into(),
                    vcpus: vm.resources.vcpus,
                    memory_bytes: vm.resources.memory.as_bytes(),
                    ip,
                    prefix_len,
                    gateway,
                    bridge,
                    extra_nics,
                    dns_name,
                    binary: launch.binary,
                    args: launch.args,
                    config_preview: preview,
                    log_path,
                })
            }
            Workload::Lxc(lxc) => {
                let (ip, prefix_len, gateway) = self.allocate_ip(id, lxc.network.as_str());
                let bridge = self.bridge_for_network(lxc.network.as_str());
                let extra_nics =
                    self.plan_extra_nics(id, lxc.network.as_str(), &lxc.extra_networks, false);
                let lxc_extras: Vec<LxcExtraNic> = extra_nics
                    .iter()
                    .map(|n| LxcExtraNic {
                        bridge: n.bridge.clone(),
                        ip: n.ip,
                        prefix_len: n.prefix_len,
                    })
                    .collect();
                let net = LxcNetConfig {
                    bridge: bridge.clone(),
                    ip,
                    prefix_len,
                    gateway,
                    resolv_conf: Some(self.dns_resolv_conf.clone()),
                    extra_nics: lxc_extras,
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
                    bridge,
                    extra_nics,
                    dns_name,
                    binary,
                    args: start_cmd,
                    config_preview,
                    log_path,
                })
            }
            Workload::Oci(oci) => {
                let (ip, prefix_len, gateway) = self.allocate_ip(id, oci.network.as_str());
                let bridge = self.bridge_for_network(oci.network.as_str());
                let launch = plan_oci_launch(id, oci, &self.oci_cfg).map_err(|e| e.to_string())?;
                Ok(WorkloadPlan {
                    kind: "oci".into(),
                    vcpus: oci.resources.vcpus,
                    memory_bytes: oci.resources.memory.as_bytes(),
                    ip,
                    prefix_len,
                    gateway,
                    bridge,
                    extra_nics: Vec::new(),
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
        }
    }

    pub fn summary_from_plan(&self, id: &str, plan: &WorkloadPlan) -> WorkloadSummary {
        let entry = self.refresh_entry(id);
        let sleep_meta = self.read_sleep_meta(id);
        let sleeping = entry.state == WorkloadState::Sleeping
            || (entry.state == WorkloadState::Stopped
                && sleep_meta.as_ref().is_some_and(|m| m.sleeping));
        WorkloadSummary {
            id: id.to_string(),
            kind: plan.kind.clone(),
            state: if sleeping {
                WorkloadState::Sleeping
            } else {
                entry.state
            },
            pid: entry.pid.unwrap_or(0),
            ip: entry.ip.unwrap_or(plan.ip).to_string(),
            dns_name: plan.dns_name.clone(),
            vcpus: plan.vcpus,
            memory_bytes: plan.memory_bytes,
            image: None,
            network: None,
            command_line: plan.command_line(),
            config_preview: plan.config_preview.clone(),
            log_path: plan.log_path.display().to_string(),
            message: entry.last_error.unwrap_or_default(),
            sleeping,
            slept_at_ms: sleep_meta.filter(|m| m.sleeping).map(|m| m.slept_at_ms),
        }
    }

    pub fn summary(&self, id: &str, workload: &Workload) -> Result<WorkloadSummary, String> {
        let plan = self.plan(id, workload)?;
        let mut s = self.summary_from_plan(id, &plan);
        let image = match workload {
            Workload::Vm(v) => Some(v.image.clone()),
            Workload::Lxc(l) => Some(l.template.clone()),
            Workload::Oci(o) => Some(o.image.clone()),
        };
        s.image = image;
        s.network = Some(workload.network().to_string());
        Ok(s)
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
                    image: None,
                    network: None,
                    command_line: String::new(),
                    config_preview: String::new(),
                    log_path: String::new(),
                    message: err,
                    sleeping: false,
                    slept_at_ms: None,
                }),
            }
        }
        out
    }


    pub(crate) fn pid_path(&self, id: &str) -> PathBuf {
        self.pids_dir.join(format!("{id}.pid"))
    }

    pub(crate) fn set_entry(&self, id: &str, entry: RuntimeEntry) {
        if let Ok(mut map) = self.runtimes.write() {
            map.insert(id.to_string(), entry);
        }
    }

    pub(crate) fn refresh_entry(&self, id: &str) -> RuntimeEntry {
        {
            let map = self.runtimes.read().unwrap();
            if let Some(entry) = map.get(id) {
                let stale_pid = entry.state == WorkloadState::Running
                    && entry.pid.is_some_and(|pid| !process_alive(pid));
                if !stale_pid {
                    return entry.clone();
                }
            }
        }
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
