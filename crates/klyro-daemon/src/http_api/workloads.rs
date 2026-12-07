use super::workload_edit::HttpWorkloadMount;
use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use klyro_auth::Role;
use klyro_core::manifest::{
    LxcWorkload, OciWorkload, OffloadHooks, Resources, VmWorkload, VmmKind, Workload,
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
    dns_name: String,
    vcpus: u32,
    memory_bytes: u64,
    command_line: String,
    log_path: String,
    message: String,
}

#[derive(Serialize)]
pub(crate) struct HttpWorkloadNic {
    index: usize,
    network: String,
    bridge: String,
    ip: String,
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
    start_on_boot: bool,
    mounts: Vec<HttpWorkloadMount>,
    env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cloud_init: Option<CloudInitConfig>,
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
    #[serde(default = "default_true")]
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
}

#[derive(Deserialize)]
pub(crate) struct UpdateCloudInitBody {
    cloud_init: CloudInitConfig,
    #[serde(default)]
    reset_disk: bool,
    #[serde(default)]
    restart: bool,
}

fn default_true() -> bool {
    true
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
    headers: HeaderMap,
    Json(body): Json<CreateWorkloadBody>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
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
    let resources = Resources {
        vcpus: body.vcpus.max(1),
        memory,
        gpu: None,
        pci_passthrough: Vec::new(),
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
            Workload::Vm(VmWorkload {
                vmm,
                image,
                cloud_init,
                network,
                extra_networks,
                dns_name,
                resources,
                disks: Vec::new(),
                mounts: MountMap::default(),
                offload_hooks: OffloadHooks::default(),
                start_on_boot: body.start_on_boot,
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
            })
        }
        other => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("unsupported workload kind '{other}' (expected vm, lxc, or oci)"),
            ));
        }
    };

    let mut st = svc.raft.state();
    st.workloads.insert(id.as_str().to_string(), workload.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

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
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut st = svc.raft.state();
    let Some(wk) = st.workloads.remove(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let _ = svc.workloads.stop(&id, &wk, true).await;
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    let svc_dns = svc.clone();
    tokio::spawn(async move {
        let _ = svc_dns.sync_dnsmasq().await;
    });
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_import_compose(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ImportComposeBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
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
        let mut st = svc.raft.state();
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
        let _ = svc.sync_live_engines(&svc.raft.state());
    }

    Ok(Json(serde_json::json!({
        "applied": !body.dry_run,
        "workloads": imported_ids,
        "toml": toml_preview,
    })))
}

pub(crate) async fn http_list_workloads(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<Vec<HttpWorkload>>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let st = svc.raft.state();
    let list = svc
        .workloads
        .list(&st.workloads)
        .into_iter()
        .map(to_http_workload)
        .collect();
    Ok(Json(list))
}

pub(crate) async fn http_inspect_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<HttpInspectWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let summary = svc
        .workloads
        .summary(&id, &wk)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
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
        Workload::Vm(v) => Some(&v.mounts),
        Workload::Lxc(v) => Some(&v.mounts),
        Workload::Oci(v) => Some(&v.mounts),
        Workload::Kubernetes(_) => None,
    };
    let mounts: Vec<HttpWorkloadMount> = raw_mounts
        .map(|m| {
            m.iter()
                .map(|(p, spec)| HttpWorkloadMount {
                    guest_path: p.as_str().to_string(),
                    source: spec.source.clone(),
                    mode: match spec.mode {
                        klyro_core::manifest::MountMode::Ro => "ro".into(),
                        klyro_core::manifest::MountMode::Rw => "rw".into(),
                    },
                })
                .collect()
        })
        .unwrap_or_default();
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
        Workload::Kubernetes(v) => (None, Some(v.network.as_str().to_string())),
    };
    let extra_networks: Vec<String> = wk
        .extra_networks()
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let mut nics = Vec::new();
    if let Ok(plan) = svc.workloads.plan(&id, &wk) {
        let primary_mac = if matches!(wk, Workload::Vm(_)) {
            klyro_vmm::deterministic_mac(&id)
        } else {
            String::new()
        };
        nics.push(HttpWorkloadNic {
            index: 0,
            network: network.clone().unwrap_or_else(|| "sdn.default".into()),
            bridge: plan.bridge,
            ip: plan.ip.to_string(),
            mac: primary_mac,
            primary: true,
        });
        for (idx, nic) in plan.extra_nics.into_iter().enumerate() {
            nics.push(HttpWorkloadNic {
                index: idx + 1,
                network: nic.network,
                bridge: nic.bridge,
                ip: nic.ip.to_string(),
                mac: nic.mac,
                primary: false,
            });
        }
    }
    Ok(Json(HttpInspectWorkload {
        workload: to_http_workload(summary),
        config_preview,
        image,
        network,
        extra_networks,
        nics,
        start_on_boot,
        mounts,
        env,
        restart,
        disk_size_bytes,
        cloud_init,
    }))
}

pub(crate) async fn http_update_cloud_init(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateCloudInitBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let mut st = svc.raft.state();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let Workload::Vm(vm) = wk else {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "cloud-init is only supported on VM workloads",
        ));
    };

    vm.cloud_init = if body.cloud_init.is_active() {
        Some(body.cloud_init.to_manifest_map())
    } else {
        None
    };
    let updated_wk = wk.clone();

    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if body.reset_disk || body.restart {
        let _ = svc.workloads.stop(&id, &updated_wk, false).await;
    }
    if body.reset_disk {
        svc.workloads.reset_vm_disk(&id);
    }
    if body.restart {
        svc.workloads
            .start(&id, &updated_wk, &svc.dns_zone, false)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    }

    let msg = if body.reset_disk && body.restart {
        format!("Saved cloud-init, reset VM disk, and rebooted '{id}'")
    } else if body.restart {
        format!("Saved cloud-init seed ISO and restarted '{id}'")
    } else {
        format!("Saved cloud-init configuration for '{id}'")
    };
    svc.tasks.record_instant(
        "workload.cloud_init",
        format!("Update cloud-init on '{id}'"),
        &id,
        true,
        &msg,
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub(crate) fn to_http_workload(s: crate::workloads::WorkloadSummary) -> HttpWorkload {
    HttpWorkload {
        id: s.id,
        kind: s.kind,
        state: s.state.as_str().into(),
        pid: s.pid,
        ip: s.ip,
        dns_name: s.dns_name,
        vcpus: s.vcpus,
        memory_bytes: s.memory_bytes,
        command_line: s.command_line,
        log_path: s.log_path,
        message: s.message,
    }
}

