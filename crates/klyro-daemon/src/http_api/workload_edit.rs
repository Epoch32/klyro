use super::workload_ops::validate_pci_list;
use super::workload_storage::{HttpWorkloadDisk, parse_and_provision_vm_disks};
use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::snapshots::{
    create_local_snapshot, delete_local_snapshot, rollback_local_snapshot,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use klyro_core::manifest::{MountMode, MountSpec, RestartPolicy, VmmKind, Workload};
use klyro_core::types::{ByteSize, Hostname, MountMap, MountPath, NetworkRef};
use klyro_raft::StateCommand;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HttpWorkloadMount {
    pub guest_path: String,
    pub source: String,
    #[serde(default = "default_rw")]
    pub mode: String,
}

fn default_rw() -> String {
    "rw".into()
}

#[derive(Deserialize)]
pub(crate) struct UpdateWorkloadBody {
    vcpus: Option<u32>,
    memory: Option<String>,
    vmm: Option<String>,
    image: Option<String>,
    network: Option<String>,
    extra_networks: Option<Vec<String>>,
    start_on_boot: Option<bool>,
    dns_name: Option<String>,
    restart: Option<String>,
    env: Option<BTreeMap<String, String>>,
    mounts: Option<Vec<HttpWorkloadMount>>,
    disks: Option<Vec<HttpWorkloadDisk>>,
    pci_passthrough: Option<Vec<String>>,
    target_node: Option<Option<u64>>,
    disk_grow_gib: Option<u64>,
    boot_order: Option<String>,
    cdrom_iso: Option<String>,
    mac_address: Option<String>,
    #[serde(default)]
    restart_now: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct QuickShareMountBody {
    #[serde(default)]
    guest_path: String,
    #[serde(default)]
    restart_now: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct CreateSnapshotBody {
    #[serde(default)]
    note: String,
}

#[derive(Deserialize, Default)]
pub(crate) struct RollbackSnapshotBody {
    #[serde(default = "klyro_core::default_true")]
    restart: bool,
}


fn parse_mounts(items: Vec<HttpWorkloadMount>) -> Result<MountMap<MountSpec>, String> {
    let mut map = MountMap::default();
    for item in items {
        let gp = item.guest_path.trim();
        let src = item.source.trim();
        if gp.is_empty() || src.is_empty() {
            continue;
        }
        let path = MountPath::parse(gp).map_err(|e| format!("invalid guest_path '{gp}': {e}"))?;
        let mode = if item.mode.trim().eq_ignore_ascii_case("ro") {
            MountMode::Ro
        } else {
            MountMode::Rw
        };
        map.insert(
            path,
            MountSpec {
                source: src.to_string(),
                mode,
            },
        );
    }
    Ok(map)
}

fn parse_restart(raw: &str) -> RestartPolicy {
    match raw.trim().to_ascii_lowercase().as_str() {
        "always" => RestartPolicy::Always,
        "on_failure" | "on-failure" => RestartPolicy::OnFailure,
        "no" | "never" => RestartPolicy::No,
        _ => RestartPolicy::UnlessStopped,
    }
}

pub(crate) async fn http_update_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    Json(body): Json<UpdateWorkloadBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("workload '{id}' not found"),
        ));
    };
    let previous = wk.clone();

    let parsed_mem = match body.memory.as_deref() {
        Some(m) if !m.trim().is_empty() => Some(
            ByteSize::parse(m.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid memory: {e}")))?,
        ),
        _ => None,
    };
    let parsed_dns = match body.dns_name.as_deref() {
        Some(d) if d.trim().is_empty() => Some(None),
        Some(d) => Some(Some(
            Hostname::parse(d.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid DNS name: {e}")))?,
        )),
        None => None,
    };
    let parsed_network = match body.network.as_deref() {
        Some(n) if !n.trim().is_empty() => Some(
            NetworkRef::parse(n.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network: {e}")))?,
        ),
        _ => None,
    };
    let parsed_extra_networks = match body.extra_networks {
        Some(list) => {
            let mut out: Vec<NetworkRef> = Vec::new();
            for raw in list {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed = NetworkRef::parse(trimmed).map_err(|e| {
                    api_err(
                        StatusCode::BAD_REQUEST,
                        format!("invalid extra network '{trimmed}': {e}"),
                    )
                })?;
                if !out.iter().any(|n| n.as_str() == parsed.as_str()) {
                    out.push(parsed);
                }
            }
            Some(out)
        }
        None => None,
    };
    let parsed_mounts = match body.mounts {
        Some(list) => Some(
            parse_mounts(list).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        ),
        None => None,
    };
    let parsed_pci = match body.pci_passthrough {
        Some(list) => Some(
            validate_pci_list(&list).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        ),
        None => None,
    };
    let parsed_disks = match body.disks {
        Some(list) => Some(
            parse_and_provision_vm_disks(list, &svc.data_dir, &id)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        ),
        None => None,
    };
    let parsed_boot_order = match body.boot_order.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            super::workload_vm_ops::parse_boot_order(raw)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        ),
        None => None,
    };
    let parsed_mac = match body.mac_address.as_deref() {
        Some(raw) if raw.trim().is_empty() => Some(None),
        Some(raw) => Some(Some(
            klyro_vmm::validate_mac_address(raw)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
        )),
        None => None,
    };

    match wk {
        Workload::Vm(vm) => {
            if let Some(v) = body.vcpus {
                vm.resources.vcpus = v.max(1);
            }
            if let Some(m) = parsed_mem {
                vm.resources.memory = m;
            }
            if let Some(vmm_str) = body.vmm.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                vm.vmm = if vmm_str.eq_ignore_ascii_case("qemu") {
                    VmmKind::Qemu
                } else {
                    VmmKind::CloudHypervisor
                };
            }
            if let Some(img) = body.image.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                vm.image = img.to_string();
            }
            if let Some(net) = parsed_network {
                vm.network = net;
            }
            if let Some(extras) = parsed_extra_networks {
                vm.extra_networks = extras
                    .into_iter()
                    .filter(|n| n.as_str() != vm.network.as_str())
                    .collect();
            } else {
                vm.extra_networks
                    .retain(|n| n.as_str() != vm.network.as_str());
            }
            if let Some(b) = body.start_on_boot {
                vm.start_on_boot = b;
            }
            if let Some(d) = parsed_dns {
                vm.dns_name = d;
            }
            if let Some(m) = parsed_mounts {
                vm.mounts = m;
            }
            if let Some(d) = parsed_disks {
                vm.disks = d;
            }
            if let Some(pci) = parsed_pci {
                vm.resources.pci_passthrough = pci;
            }
            if let Some(tn) = body.target_node {
                vm.target_node = tn;
            }
            if let Some(bo) = parsed_boot_order {
                vm.boot_order = bo;
            }
            if let Some(iso) = body.cdrom_iso {
                let t = iso.trim();
                vm.cdrom_iso = (!t.is_empty()).then(|| t.to_string());
            }
            if let Some(mac) = parsed_mac {
                vm.mac_address = mac;
            }
        }
        Workload::Lxc(lxc) => {
            if let Some(v) = body.vcpus {
                lxc.resources.vcpus = v.max(1);
            }
            if let Some(m) = parsed_mem {
                lxc.resources.memory = m;
            }
            if let Some(tpl) = body.image.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                lxc.template = tpl.to_string();
            }
            if let Some(net) = parsed_network {
                lxc.network = net;
            }
            if let Some(extras) = parsed_extra_networks {
                lxc.extra_networks = extras
                    .into_iter()
                    .filter(|n| n.as_str() != lxc.network.as_str())
                    .collect();
            } else {
                lxc.extra_networks
                    .retain(|n| n.as_str() != lxc.network.as_str());
            }
            if let Some(b) = body.start_on_boot {
                lxc.start_on_boot = b;
            }
            if let Some(d) = parsed_dns {
                lxc.dns_name = d;
            }
            if let Some(m) = parsed_mounts {
                lxc.mounts = m;
            }
            if let Some(tn) = body.target_node {
                lxc.target_node = tn;
            }
        }
        Workload::Oci(oci) => {
            if let Some(v) = body.vcpus {
                oci.resources.vcpus = v.max(1);
            }
            if let Some(m) = parsed_mem {
                oci.resources.memory = m;
            }
            if let Some(img) = body.image.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                oci.image = img.to_string();
            }
            if let Some(net) = parsed_network {
                oci.network = net;
            }
            if let Some(b) = body.start_on_boot {
                oci.start_on_boot = b;
            }
            if let Some(d) = parsed_dns {
                oci.dns_name = d;
            }
            if let Some(r) = body.restart.as_deref() {
                oci.restart = parse_restart(r);
            }
            if let Some(e) = body.env {
                oci.env = e;
            }
            if let Some(m) = parsed_mounts {
                oci.mounts = m;
            }
            if let Some(tn) = body.target_node {
                oci.target_node = tn;
            }
        }
    }

    let updated = wk.clone();
    // Auto-create any host:// mount directories immediately so the Files tab can browse them right away.
    let active_mounts = match &updated {
        Workload::Vm(vm) => &vm.mounts,
        Workload::Lxc(lxc) => &lxc.mounts,
        Workload::Oci(oci) => &oci.mounts,
    };
    for spec in active_mounts.values() {
        if !spec.source.starts_with("offload.") {
            let hp = klyro_vmm::resolve_host_mount_path(&spec.source);
            if hp.starts_with('/') {
                let _ = std::fs::create_dir_all(&hp);
            }
        }
    }
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Optional VM root disk expansion (only grows, never shrinks; live on QEMU when not restarting)
    let mut disk_note = String::new();
    if let Some(target_gib) = body.disk_grow_gib.filter(|&g| g > 0)
        && let Workload::Vm(ref vm) = updated
    {
        let disk_path = svc.data_dir.join("disks").join(format!("{id}.raw"));
        if disk_path.exists() {
            let cur_bytes = std::fs::metadata(&disk_path).map(|m| m.len()).unwrap_or(0);
            let target_bytes = target_gib.saturating_mul(1024 * 1024 * 1024);
            if target_bytes > cur_bytes {
                let try_live = !body.restart_now && matches!(vm.vmm, VmmKind::Qemu);
                if !try_live {
                    let _ = svc.workloads.stop(&id, &updated, false).await;
                }
                let st_res = Command::new("truncate")
                    .args(["-s", &format!("{target_gib}G")])
                    .arg(&disk_path)
                    .status()
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                if !st_res.success() {
                    return Err(api_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("truncate exited with {st_res}"),
                    ));
                }
                if try_live
                    && svc
                        .workloads
                        .live_resize_vm_disk(&id, vm.vmm, "root", target_bytes)
                        .await
                        .unwrap_or(false)
                {
                    disk_note = format!(" and grew root disk to {target_gib} GiB live");
                } else {
                    disk_note = format!(" and grew disk to {target_gib} GiB");
                }
            }
        }
    }

    svc.sync_workload_dns(&svc.raft.state());
    let _ = svc.sync_dnsmasq().await;

    let mut live_note = String::new();
    if body.restart_now {
        let _ = svc.workloads.stop(&id, &updated, false).await;
        svc.workloads
            .start(&id, &updated, &svc.dns_zone, false)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    } else {
        let notes = super::workload_vm_ops::apply_live_vm_updates(&svc, &id, &previous, &updated).await;
        if !notes.is_empty() {
            live_note = format!(" ({})", notes.join("; "));
        }
    }

    let msg = if body.restart_now {
        format!("Updated '{id}'{disk_note} and restarted workload")
    } else {
        format!("Saved configuration for '{id}'{disk_note}{live_note}")
    };
    svc.tasks.record_instant(
        "workload.update",
        format!("Update workload '{id}'"),
        &id,
        true,
        &msg,
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

/// One-click dedicated host folder provisioning (`<data_dir>/shares/<id>[/<slug>]`) attached to a workload.
pub(crate) async fn http_quick_share_mount(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    body: Option<Json<QuickShareMountBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let req = body.map(|b| b.0).unwrap_or_default();

    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("workload '{id}' not found"),
        ));
    };

    let mounts = match wk {
        Workload::Vm(vm) => &mut vm.mounts,
        Workload::Lxc(lxc) => &mut lxc.mounts,
        Workload::Oci(oci) => &mut oci.mounts,
    };

    let guest_path_str = if !req.guest_path.trim().is_empty() {
        req.guest_path.trim().to_string()
    } else if !mounts.iter().any(|(p, _)| p.as_str() == "/mnt/shared") {
        "/mnt/shared".to_string()
    } else {
        let mut n = 2usize;
        loop {
            let cand = format!("/mnt/shared-{n}");
            if !mounts.iter().any(|(p, _)| p.as_str() == cand) {
                break cand;
            }
            n += 1;
        }
    };
    let parsed_gp = MountPath::parse(&guest_path_str)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid guest_path: {e}")))?;

    let base_share = svc.data_dir.join("shares").join(&id);
    let slug: String = guest_path_str
        .trim_start_matches('/')
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let host_dir = if guest_path_str == "/mnt/shared" {
        base_share
    } else {
        base_share.join(if slug.is_empty() { "share" } else { &slug })
    };
    std::fs::create_dir_all(&host_dir).map_err(|e| {
        api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create shared folder '{}': {e}", host_dir.display()),
        )
    })?;

    let source = format!("host://{}", host_dir.display());
    mounts.insert(
        parsed_gp,
        MountSpec {
            source: source.clone(),
            mode: MountMode::Rw,
        },
    );

    let updated = wk.clone();
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut restarted = false;
    if req.restart_now {
        let _ = svc.workloads.stop(&id, &updated, false).await;
        svc.workloads
            .start(&id, &updated, &svc.dns_zone, false)
            .await
            .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
        restarted = true;
    }

    let msg = if restarted {
        format!("Created unique shared folder at {guest_path_str} and restarted '{id}'")
    } else {
        format!("Created unique shared folder at {guest_path_str} (restart '{id}' to mount inside guest)")
    };
    svc.tasks.record_instant("workload.mount", format!("Quick share for '{id}'"), &id, true, &msg);
    svc.tasks.notify_state_changed("workloads");

    Ok(Json(serde_json::json!({
        "ok": true,
        "guest_path": guest_path_str,
        "host_path": host_dir.display().to_string(),
        "source": source,
        "restarted": restarted,
        "message": msg
    })))
}

pub(crate) async fn http_list_workload_snapshots(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let snapshots = svc.snapshots.list_for_workload(&id);
    Ok(Json(serde_json::json!({ "workload_id": id, "snapshots": snapshots })))
}

pub(crate) async fn http_create_workload_snapshot(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    body: Option<Json<CreateSnapshotBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let note = body.map(|b| b.note.clone()).unwrap_or_default();
    let rec = create_local_snapshot(&svc, &id, note)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.snapshot",
        format!("Snapshot workload '{id}'"),
        &id,
        true,
        format!("Created local snapshot '{}'", rec.id),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::to_value(rec).unwrap_or_default()))
}

pub(crate) async fn http_rollback_workload_snapshot(
    State(svc): State<ControlService>,
    Path((id, snap_id)): Path<(String, String)>,
    _auth: super::RequireAdmin,
    body: Option<Json<RollbackSnapshotBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let restart = body.map(|b| b.restart).unwrap_or(true);
    rollback_local_snapshot(&svc, &id, &snap_id, restart)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.rollback",
        format!("Rollback '{id}' to '{snap_id}'"),
        &id,
        true,
        format!("Rolled back '{id}' to snapshot '{snap_id}'"),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({
        "ok": true,
        "workload_id": id,
        "snapshot_id": snap_id,
    })))
}

pub(crate) async fn http_delete_workload_snapshot(
    State(svc): State<ControlService>,
    Path((id, snap_id)): Path<(String, String)>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    delete_local_snapshot(&svc, &id, &snap_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "deleted": true, "id": snap_id })))
}
