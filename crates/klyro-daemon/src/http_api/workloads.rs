use super::workload_edit::HttpWorkloadMount;
use super::workload_ops::{match_dhcp_lease, validate_pci_list};
use super::workload_storage::{HttpWorkloadDisk, http_vm_disks_for};
use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::{Path, State};
use axum::http::{StatusCode};
use axum::Json;
use klyro_core::manifest::{
    BootOrder, LxcWorkload, OciWorkload, OffloadHooks, Resources, VmWorkload, VmmKind, Workload,
};
use klyro_core::types::{ByteSize, Hostname, Identifier, MountMap, NetworkRef};
use klyro_raft::StateCommand;
use klyro_vmm::cloud_init::CloudInitConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct HttpWorkload {
    id: String,
    kind: String,
    state: String,
    pid: u32,
    ip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    dhcp_ip: Option<String>,
    dns_name: String,
    vcpus: u32,
    memory_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<String>,
    command_line: String,
    log_path: String,
    message: String,
    sleeping: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    slept_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_node: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_pct: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rss_bytes: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct HttpWorkloadNic {
    index: usize,
    network: String,
    bridge: String,
    ip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    dhcp_ip: Option<String>,
    mac: String,
    primary: bool,
}

#[derive(Serialize)]
pub(crate) struct HttpInspectWorkload {
    workload: HttpWorkload,
    config_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<String>,
    extra_networks: Vec<String>,
    nics: Vec<HttpWorkloadNic>,
    disks: Vec<HttpWorkloadDisk>,
    pci_passthrough: Vec<String>,
    start_on_boot: bool,
    mounts: Vec<HttpWorkloadMount>,
    env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cloud_init: Option<CloudInitConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    boot_order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cdrom_iso: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mac_address: Option<String>,
}

#[derive(Deserialize, Default)]
pub(crate) struct StartBody {
    #[serde(default)]
    pub(crate) dry_run: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct StopBody {
    #[serde(default)]
    pub(crate) force: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct LogsQuery {
    #[serde(default = "default_tail")]
    pub(crate) tail: usize,
}

fn default_tail() -> usize {
    100
}

#[derive(Deserialize)]
pub(crate) struct CreateWorkloadBody {
    id: String,
    kind: String, // "vm" | "lxc" | "oci"
    #[serde(default)]
    vmm: String, // "cloud_hypervisor" | "qemu"
    #[serde(default)]
    image: String,
    #[serde(default)]
    template: String,
    #[serde(default = "klyro_core::default_true")]
    unprivileged: bool,
    #[serde(default = "default_vcpus")]
    vcpus: u32,
    #[serde(default = "default_memory")]
    memory: String,
    #[serde(default = "default_network")]
    network: String,
    #[serde(default)]
    extra_networks: Vec<String>,
    #[serde(default)]
    dns_name: String,
    #[serde(default)]
    cloud_init: Option<CloudInitConfig>,
    #[serde(default)]
    start_on_boot: bool,
    #[serde(default)]
    pci_passthrough: Vec<String>,
    #[serde(default)]
    target_node: Option<u64>,
}

fn default_vcpus() -> u32 {
    2
}
fn default_memory() -> String {
    "2GiB".into()
}
fn default_network() -> String {
    "sdn.default".into()
}

#[derive(Deserialize)]
pub(crate) struct ImportComposeBody {
    yaml: String,
    #[serde(default = "default_network")]
    network: String,
    #[serde(default)]
    dry_run: bool,
}

pub(crate) async fn http_create_workload(
    State(svc): State<ControlService>,
    _auth: super::RequireOperator,
    Json(body): Json<CreateWorkloadBody>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    let id = Identifier::parse(body.id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid workload ID: {e}")))?;
    let memory = ByteSize::parse(body.memory.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid memory size: {e}")))?;
    let network = NetworkRef::parse(body.network.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network: {e}")))?;
    let mut extra_networks: Vec<NetworkRef> = Vec::new();
    for raw in &body.extra_networks {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == network.as_str() {
            continue;
        }
        let parsed = NetworkRef::parse(trimmed)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid extra network '{trimmed}': {e}")))?;
        if !extra_networks.iter().any(|n| n.as_str() == parsed.as_str()) {
            extra_networks.push(parsed);
        }
    }
    let dns_name = if body.dns_name.trim().is_empty() {
        None
    } else {
        Some(
            Hostname::parse(body.dns_name.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid DNS name: {e}")))?,
        )
    };
    let pci_passthrough = validate_pci_list(&body.pci_passthrough)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let resources = Resources {
        vcpus: body.vcpus.max(1),
        memory,
        gpu: None,
        pci_passthrough,
    };

    let workload = match body.kind.trim().to_ascii_lowercase().as_str() {
        "vm" => {
            let vmm = if body.vmm.eq_ignore_ascii_case("qemu") {
                VmmKind::Qemu
            } else {
                VmmKind::CloudHypervisor
            };
            let image = if body.image.trim().is_empty() {
                "debian-12-cloud".into()
            } else {
                body.image.trim().to_string()
            };
            let cloud_init = body
                .cloud_init
                .filter(|c| c.is_active())
                .map(|c| c.to_manifest_map());
            let is_iso = image.to_ascii_lowercase().ends_with(".iso");
            Workload::Vm(VmWorkload {
                vmm,
                image: image.clone(),
                cloud_init,
                network,
                extra_networks,
                dns_name,
                resources,
                disks: Vec::new(),
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
                start_on_boot: body.start_on_boot,
                target_node: body.target_node,
                boot_order: if is_iso { BootOrder::CdromFirst } else { BootOrder::DiskFirst },
                cdrom_iso: is_iso.then_some(image),
                mac_address: None,
            })
        }
        "lxc" => {
            let template = if body.template.trim().is_empty() {
                "debian-12".into()
            } else {
                body.template.trim().to_string()
            };
            Workload::Lxc(LxcWorkload {
                template,
                unprivileged: body.unprivileged,
                rootfs_size: Some(ByteSize::parse("20GiB").unwrap()),
                network,
                extra_networks,
                dns_name,
                resources,
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
                start_on_boot: body.start_on_boot,
                target_node: body.target_node,
            })
        }
        "oci" => {
            let image = body.image.trim();
            if image.is_empty() {
                return Err(api_err(StatusCode::BAD_REQUEST, "OCI container image is required"));
            }
            Workload::Oci(OciWorkload {
                image: image.to_string(),
                command: None,
                network,
                dns_name,
                resources,
                env: BTreeMap::new(),
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
                restart: Default::default(),
                start_on_boot: body.start_on_boot,
                target_node: body.target_node,
            })
        }
        other => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("unsupported workload kind '{other}' (expected vm, lxc, or oci)"),
            ));
        }
    };

    let mut st = (*svc.raft.state()).clone();
    st.workloads.insert(id.as_str().to_string(), workload.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    svc.sync_workload_dns(&svc.raft.state());

    let summary = svc
        .workloads
        .summary(id.as_str(), &workload)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.record_instant(
        "workload.create",
        format!("Create {} '{}'", summary.kind, summary.id),
        &summary.id,
        true,
        format!("Committed to Raft ({} vCPU)", summary.vcpus),
    );
    svc.tasks.notify_state_changed("workloads");
    let svc_dns = svc.clone();
    tokio::spawn(async move {
        let _ = svc_dns.sync_dnsmasq().await;
    });
    Ok(Json(to_http_workload(summary)))
}

pub(crate) async fn http_delete_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.remove(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let _ = svc.workloads.stop(&id, &wk, true).await;
    if let Some(lease) = svc.sandboxes.remove(&id)
        && let Some(host) = lease.published_hostname
    {
        let _ = svc.routes.remove(&host).await;
    }
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    svc.sync_workload_dns(&svc.raft.state());
    let svc_dns = svc.clone();
    tokio::spawn(async move {
        let _ = svc_dns.sync_dnsmasq().await;
    });
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_import_compose(
    State(svc): State<ControlService>,
    _auth: super::RequireOperator,
    Json(body): Json<ImportComposeBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let manifest = klyro_container::import_docker_compose_yaml(&body.yaml, &body.network)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let toml_preview = toml::to_string_pretty(&manifest)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let imported_ids: Vec<String> = manifest
        .workload
        .keys()
        .map(|k| k.as_str().to_string())
        .collect();

    if !body.dry_run {
        let mut st = (*svc.raft.state()).clone();
        for (k, w) in manifest.workload.iter() {
            st.workloads.insert(k.as_str().to_string(), w.clone());
        }
        svc.raft
            .commit(StateCommand::ApplyBundle {
                providers: st.providers,
                offloads: st.offloads,
                workloads: st.workloads,
            })
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        svc.sync_workload_dns(&svc.raft.state());
    }

    Ok(Json(serde_json::json!({
        "applied": !body.dry_run,
        "workloads": imported_ids,
        "toml": toml_preview,
    })))
}

pub(crate) async fn http_list_workloads(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<Vec<HttpWorkload>>, ApiErr> {
    let st = svc.raft.state();
    let leases = svc.dnsmasq.read_active_leases();
    let list = svc
        .workloads
        .list(&st.workloads)
        .into_iter()
        .map(|s| {
            let wk = st.workloads.get(&s.id);
            let mut item = to_http_workload(s);
            if let Some(wk) = wk {
                let mac = match wk {
                    Workload::Vm(vm) => klyro_vmm::primary_mac_for(&item.id, vm.mac_address.as_deref()),
                    _ => String::new(),
                };
                item.dhcp_ip = match_dhcp_lease(&leases, &item.id, &item.dns_name, &mac);
                item.target_node = wk.target_node();
                if item.state == "running" {
                    let m = svc.workloads.latest_metrics(&item.id)
                        .unwrap_or_else(|| svc.workloads.sample_metrics(&item.id, wk).current);
                    item.cpu_pct = Some(m.cpu_pct);
                    item.rss_bytes = Some(m.rss_bytes);
                }
            }
            item
        })
        .collect();
    Ok(Json(list))
}

pub(crate) async fn http_inspect_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<Json<HttpInspectWorkload>, ApiErr> {
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let plan = svc
        .workloads
        .plan(&id, &wk)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let summary = svc.workloads.summary_from_plan(&id, &plan);
    let config_preview = summary.config_preview.clone();
    let cloud_init = match &wk {
        Workload::Vm(vm) => Some(
            vm.cloud_init
                .as_ref()
                .map(CloudInitConfig::from_manifest_map)
                .unwrap_or_default(),
        ),
        _ => None,
    };
    let start_on_boot = wk.start_on_boot();
    let raw_mounts = match &wk {
        Workload::Vm(v) => &v.mounts,
        Workload::Lxc(v) => &v.mounts,
        Workload::Oci(v) => &v.mounts,
    };
    let mounts: Vec<HttpWorkloadMount> = raw_mounts
        .iter()
        .map(|(p, spec)| HttpWorkloadMount {
            guest_path: p.as_str().to_string(),
            source: spec.source.clone(),
            mode: match spec.mode {
                klyro_core::manifest::MountMode::Ro => "ro".into(),
                klyro_core::manifest::MountMode::Rw => "rw".into(),
            },
        })
        .collect();
    let (env, restart) = match &wk {
        Workload::Oci(o) => (
            o.env.clone(),
            Some(match o.restart {
                klyro_core::manifest::RestartPolicy::Always => "always".into(),
                klyro_core::manifest::RestartPolicy::OnFailure => "on_failure".into(),
                klyro_core::manifest::RestartPolicy::No => "no".into(),
                klyro_core::manifest::RestartPolicy::UnlessStopped => "unless_stopped".into(),
            }),
        ),
        _ => (BTreeMap::new(), None),
    };
    let disk_size_bytes = match &wk {
        Workload::Vm(_) => std::fs::metadata(svc.data_dir.join("disks").join(format!("{id}.raw")))
            .ok()
            .map(|m| m.len()),
        _ => None,
    };
    let (image, network) = match &wk {
        Workload::Vm(v) => (Some(v.image.clone()), Some(v.network.as_str().to_string())),
        Workload::Lxc(v) => (Some(v.template.clone()), Some(v.network.as_str().to_string())),
        Workload::Oci(v) => (Some(v.image.clone()), Some(v.network.as_str().to_string())),
    };
    let extra_networks: Vec<String> = wk
        .extra_networks()
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let leases = svc.dnsmasq.read_active_leases();
    let mut nics = Vec::new();
    let primary_mac = match &wk {
        Workload::Vm(vm) => klyro_vmm::primary_mac_for(&id, vm.mac_address.as_deref()),
        _ => String::new(),
    };
    let (boot_order, cdrom_iso, mac_address) = match &wk {
        Workload::Vm(vm) => {
            let eff_iso = vm.cdrom_iso.clone().or_else(|| {
                vm.image
                    .to_ascii_lowercase()
                    .ends_with(".iso")
                    .then(|| vm.image.clone())
            });
            (
                Some(super::workload_vm_ops::boot_order_str(vm.boot_order).to_string()),
                eff_iso,
                vm.mac_address.clone(),
            )
        }
        _ => (None, None, None),
    };
    let primary_dhcp_ip = match_dhcp_lease(&leases, &id, &summary.dns_name, &primary_mac);
    nics.push(HttpWorkloadNic {
        index: 0,
        network: network.clone().unwrap_or_else(|| "sdn.default".into()),
        bridge: plan.bridge,
        ip: plan.ip.to_string(),
        dhcp_ip: primary_dhcp_ip.clone(),
        mac: primary_mac,
        primary: true,
    });
    for (idx, nic) in plan.extra_nics.into_iter().enumerate() {
        let nic_dhcp = match_dhcp_lease(&leases, &format!("{id}-nic{}", idx + 1), "", &nic.mac);
        nics.push(HttpWorkloadNic {
            index: idx + 1,
            network: nic.network,
            bridge: nic.bridge,
            ip: nic.ip.to_string(),
            dhcp_ip: nic_dhcp,
            mac: nic.mac,
            primary: false,
        });
    }
    let mut http_wk = to_http_workload(summary);
    http_wk.dhcp_ip = primary_dhcp_ip;
    http_wk.target_node = wk.target_node();
    Ok(Json(HttpInspectWorkload {
        workload: http_wk,
        config_preview,
        image,
        network,
        extra_networks,
        nics,
        disks: http_vm_disks_for(&wk),
        pci_passthrough: wk.pci_passthrough().to_vec(),
        start_on_boot,
        mounts,
        env,
        restart,
        disk_size_bytes,
        cloud_init,
        boot_order,
        cdrom_iso,
        mac_address,
    }))
}

pub(crate) fn to_http_workload(s: crate::workloads::WorkloadSummary) -> HttpWorkload {
    HttpWorkload {
        id: s.id,
        kind: s.kind,
        state: s.state.as_str().into(),
        pid: s.pid,
        ip: s.ip,
        dhcp_ip: None,
        dns_name: s.dns_name,
        vcpus: s.vcpus,
        memory_bytes: s.memory_bytes,
        image: s.image,
        network: s.network,
        command_line: s.command_line,
        log_path: s.log_path,
        message: s.message,
        sleeping: s.sleeping,
        slept_at_ms: s.slept_at_ms,
        target_node: None,
        cpu_pct: None,
        rss_bytes: None,
    }
}

