use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use klyro_core::manifest::{BootOrder, Workload};
use klyro_core::types::ByteSize;
use klyro_raft::StateCommand;
use klyro_vmm::storage::resolve_disk_source;
use serde::Deserialize;
use std::path::PathBuf;

pub(crate) fn parse_boot_order(raw: &str) -> Result<BootOrder, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "disk_first" | "disk-first" | "disk" => Ok(BootOrder::DiskFirst),
        "cdrom_first" | "cdrom-first" | "cdrom" | "iso" => Ok(BootOrder::CdromFirst),
        "network_first" | "network-first" | "network" | "pxe" => Ok(BootOrder::NetworkFirst),
        other => Err(format!(
            "invalid boot_order '{other}' (expected disk_first, cdrom_first, or network_first)"
        )),
    }
}

pub(crate) fn boot_order_str(bo: BootOrder) -> &'static str {
    match bo {
        BootOrder::DiskFirst => "disk_first",
        BootOrder::CdromFirst => "cdrom_first",
        BootOrder::NetworkFirst => "network_first",
    }
}

/// Applies non-disruptive live VM/LXC updates after a config save when `restart_now` is false.
pub(crate) async fn apply_live_vm_updates(
    svc: &ControlService,
    id: &str,
    previous: &Workload,
    updated: &Workload,
) -> Vec<String> {
    let mut notes = Vec::new();
    match svc
        .workloads
        .reconcile_live_extra_nics(id, previous, updated)
        .await
    {
        Ok(Some(note)) => notes.push(note),
        Ok(None) => {}
        Err(err) => notes.push(format!("restart to apply NIC changes ({err})")),
    }
    match svc
        .workloads
        .reconcile_live_vm_disks(id, previous, updated)
        .await
    {
        Ok(Some(note)) => notes.push(note),
        Ok(None) => {}
        Err(err) => notes.push(format!("restart to apply disk changes ({err})")),
    }
    if let (Workload::Vm(prev_vm), Workload::Vm(new_vm)) = (previous, updated) {
        if prev_vm.cdrom_iso != new_vm.cdrom_iso {
            match svc
                .workloads
                .live_change_cdrom_iso(id, new_vm.vmm, new_vm.cdrom_iso.as_deref())
                .await
            {
                Ok(true) => {
                    if new_vm.cdrom_iso.is_some() {
                        notes.push("swapped optical ISO live".into());
                    } else {
                        notes.push("ejected optical ISO live".into());
                    }
                }
                Ok(false) => {}
                Err(err) => notes.push(format!("restart to apply ISO change ({err})")),
            }
        }
        if prev_vm.resources.vcpus != new_vm.resources.vcpus
            || prev_vm.resources.memory.as_bytes() != new_vm.resources.memory.as_bytes()
        {
            match crate::workloads::systemd::update_live_vm_cgroup_limits(
                id,
                new_vm.resources.vcpus,
                new_vm.resources.memory.as_bytes(),
            )
            .await
            {
                Ok(true) => notes.push("updated cgroups v2 limits live".into()),
                Ok(false) => {}
                Err(err) => notes.push(format!("cgroups update skipped ({err})")),
            }
        }
    }
    notes
}

#[derive(Deserialize)]
pub(crate) struct SetVmIsoBody {
    #[serde(default)]
    pub iso: Option<String>,
    #[serde(default)]
    pub boot_order: Option<String>,
}

/// Mounts, swaps, or ejects a VM's primary optical ISO (live on running VMs).
pub(crate) async fn http_set_vm_iso(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    Json(body): Json<SetVmIsoBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let parsed_bo = match body.boot_order.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_boot_order(raw).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?),
        None => None,
    };
    let next_iso = body
        .iso
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if let Some(ref iso_ref) = next_iso {
        let resolved = resolve_disk_source(iso_ref, &svc.workloads.vmm.images_dir)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
        if !PathBuf::from(&resolved).is_file() {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("ISO image '{iso_ref}' not found in {}", svc.workloads.vmm.images_dir),
            ));
        }
    }

    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let Workload::Vm(vm) = wk else {
        return Err(api_err(StatusCode::BAD_REQUEST, "ISO control is only supported on VM workloads"));
    };

    vm.cdrom_iso = next_iso.clone();
    if let Some(bo) = parsed_bo {
        vm.boot_order = bo;
    }
    if next_iso.is_none() && vm.image.to_ascii_lowercase().ends_with(".iso") {
        let vm_disk = svc.data_dir.join("disks").join(format!("{id}.raw"));
        if vm_disk.is_file() {
            vm.image = vm_disk.display().to_string();
            vm.boot_order = BootOrder::DiskFirst;
        }
    }
    let vmm = vm.vmm;
    let eff_bo = vm.boot_order;
    let eff_iso = vm.cdrom_iso.clone();

    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let live_applied = svc
        .workloads
        .live_change_cdrom_iso(&id, vmm, eff_iso.as_deref())
        .await
        .unwrap_or(false);

    let msg = match (&eff_iso, live_applied) {
        (Some(iso), true) => format!("Mounted ISO '{iso}' live on '{id}'"),
        (Some(iso), false) => format!("Attached ISO '{iso}' for next boot on '{id}'"),
        (None, true) => format!("Ejected ISO live from '{id}'"),
        (None, false) => format!("Ejected ISO from '{id}'"),
    };
    svc.tasks.record_instant("workload.iso", format!("Update ISO on '{id}'"), &id, true, &msg);
    svc.tasks.notify_state_changed("workloads");

    Ok(Json(serde_json::json!({
        "ok": true,
        "live_applied": live_applied,
        "cdrom_iso": eff_iso,
        "boot_order": boot_order_str(eff_bo),
        "message": msg,
    })))
}

#[derive(Deserialize)]
pub(crate) struct ResizeVmDiskBody {
    pub disk_name: String,
    pub target_gib: u64,
}

/// Grows a VM root or managed extra raw disk (live via QMP `block_resize` when running on QEMU).
pub(crate) async fn http_resize_vm_disk(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    Json(body): Json<ResizeVmDiskBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if body.target_gib == 0 {
        return Err(api_err(StatusCode::BAD_REQUEST, "target_gib must be greater than 0"));
    }
    let disk_name = body.disk_name.trim().to_string();
    if disk_name.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "disk_name is required"));
    }
    let target_bytes = body.target_gib.saturating_mul(1024 * 1024 * 1024);

    let mut st = (*svc.raft.state()).clone();
    let Some(wk) = st.workloads.get_mut(&id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    };
    let Workload::Vm(vm) = wk else {
        return Err(api_err(StatusCode::BAD_REQUEST, "disk resize is only supported on VM workloads"));
    };

    let (disk_path, disk_idx) = if disk_name == "root" {
        (svc.data_dir.join("disks").join(format!("{id}.raw")), None)
    } else {
        let Some(idx) = vm.disks.iter().position(|d| d.name.as_str() == disk_name) else {
            return Err(api_err(StatusCode::NOT_FOUND, format!("disk '{disk_name}' not found on VM '{id}'")));
        };
        let src = vm.disks[idx].source.trim();
        let path = if src.starts_with('/') && !src.starts_with("/dev/") {
            PathBuf::from(src)
        } else {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("disk '{disk_name}' is not a resizable raw file image"),
            ));
        };
        (path, Some(idx))
    };

    if !disk_path.is_file() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("backing image '{}' does not exist", disk_path.display()),
        ));
    }
    let cur_bytes = std::fs::metadata(&disk_path)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .len();
    if target_bytes <= cur_bytes {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!(
                "target size ({} GiB) must be larger than current size ({:.2} GiB)",
                body.target_gib,
                cur_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
            ),
        ));
    }

    let file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&disk_path)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    file.set_len(target_bytes)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let vmm = vm.vmm;
    if let Some(idx) = disk_idx {
        vm.disks[idx].size = ByteSize::parse(format!("{}GiB", body.target_gib)).ok();
        svc.raft
            .commit(StateCommand::ApplyBundle {
                providers: st.providers,
                offloads: st.offloads,
                workloads: st.workloads,
            })
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let live_applied = svc
        .workloads
        .live_resize_vm_disk(&id, vmm, &disk_name, target_bytes)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;

    let msg = if live_applied {
        format!(
            "Grew disk '{disk_name}' to {} GiB live (no restart required; resize partition/filesystem inside guest)",
            body.target_gib
        )
    } else {
        format!(
            "Grew disk '{disk_name}' to {} GiB — restart VM for guest OS to see new capacity",
            body.target_gib
        )
    };
    svc.tasks.record_instant("workload.disk_resize", format!("Resize '{disk_name}' on '{id}'"), &id, true, &msg);
    svc.tasks.notify_state_changed("workloads");

    Ok(Json(serde_json::json!({
        "ok": true,
        "live_applied": live_applied,
        "disk_name": disk_name,
        "target_gib": body.target_gib,
        "message": msg,
    })))
}
