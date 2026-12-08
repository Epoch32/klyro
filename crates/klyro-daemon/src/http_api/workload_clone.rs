use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use klyro_core::manifest::Workload;
use klyro_core::types::{Hostname, Identifier, NetworkRef};
use klyro_raft::StateCommand;
use klyro_vmm::cloud_init::CloudInitConfig;
use serde::Deserialize;
use std::fs;
use tokio::process::Command;

#[derive(Deserialize)]
pub(crate) struct CloneWorkloadBody {
    pub new_id: String,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub dns_name: Option<String>,
    #[serde(default)]
    pub start_now: bool,
}

#[derive(Deserialize)]
pub(crate) struct SaveTemplateBody {
    pub template_name: String,
    #[serde(default)]
    pub overwrite: bool,
}

fn sanitize_template_slug(raw: &str) -> Result<String, String> {
    let trimmed = raw
        .trim()
        .trim_end_matches(".raw")
        .trim_end_matches(".qcow2")
        .trim_end_matches(".img");
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || trimmed.contains("..")
    {
        return Err(
            "template name must be 1..=64 letters, digits, '-', '_', or '.' (no '..')".into(),
        );
    }
    Ok(trimmed.to_string())
}

async fn cow_copy_file(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;
    }
    let tmp = dst.with_extension("raw.part");
    let out = Command::new("cp")
        .args(["--reflink=auto", "--sparse=always"])
        .arg(src)
        .arg(&tmp)
        .output()
        .await
        .map_err(|e| format!("failed to spawn cp: {e}"))?;
    if !out.status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "disk clone failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    fs::rename(&tmp, dst).map_err(|e| format!("finalize cloned disk: {e}"))?;
    Ok(())
}

/// Instant Copy-on-Write (`--reflink=auto`) clone of a VM, LXC container, or OCI workload.
pub(crate) async fn http_clone_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CloneWorkloadBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let new_id = body.new_id.trim().to_string();
    Identifier::parse(&new_id)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid new_id: {e}")))?;

    let mut st = (*svc.raft.state()).clone();
    if st.workloads.contains_key(&new_id) {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("workload '{new_id}' already exists"),
        ));
    }
    let Some(source) = st.workloads.get(&id).cloned() else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("source workload '{id}' not found"),
        ));
    };

    let parsed_net = match body.network.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => Some(
            NetworkRef::parse(n)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network: {e}")))?,
        ),
        None => None,
    };
    let parsed_dns = match body.dns_name.as_deref() {
        Some(d) if d.trim().is_empty() => None,
        Some(d) => Some(
            Hostname::parse(d.trim())
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid DNS name: {e}")))?,
        ),
        None => None,
    };

    let mut cloned = source.clone();
    let mut disk_cloned = false;

    match &mut cloned {
        Workload::Vm(vm) => {
            if let Some(net) = parsed_net {
                vm.network = net;
                vm.extra_networks
                    .retain(|n| n.as_str() != vm.network.as_str());
            }
            vm.dns_name = parsed_dns;
            // Give the cloned VM its own hostname in Cloud-Init so first boot re-identifies cleanly
            if let Some(ci_map) = &vm.cloud_init {
                let mut ci = CloudInitConfig::from_manifest_map(ci_map);
                ci.hostname = new_id.replace('_', "-");
                vm.cloud_init = Some(ci.to_manifest_map());
            }
            let src_disk = svc.data_dir.join("disks").join(format!("{id}.raw"));
            let dst_disk = svc.data_dir.join("disks").join(format!("{new_id}.raw"));
            if src_disk.is_file() {
                cow_copy_file(&src_disk, &dst_disk)
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                disk_cloned = true;
            }
        }
        Workload::Lxc(lxc) => {
            if let Some(net) = parsed_net {
                lxc.network = net;
                lxc.extra_networks
                    .retain(|n| n.as_str() != lxc.network.as_str());
            }
            lxc.dns_name = parsed_dns;
            let src_rootfs = svc.data_dir.join("lxc").join(&id).join("rootfs");
            let dst_dir = svc.data_dir.join("lxc").join(&new_id);
            let dst_rootfs = dst_dir.join("rootfs");
            if src_rootfs.is_dir() {
                fs::create_dir_all(&dst_dir)
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let out = Command::new("cp")
                    .args(["-a", "--reflink=auto"])
                    .arg(&src_rootfs)
                    .arg(&dst_rootfs)
                    .output()
                    .await
                    .map_err(|e| {
                        api_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("failed to clone LXC rootfs: {e}"),
                        )
                    })?;
                if !out.status.success() {
                    return Err(api_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!(
                            "LXC rootfs clone failed: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                    ));
                }
                disk_cloned = true;
            }
        }
        Workload::Oci(oci) => {
            if let Some(net) = parsed_net {
                oci.network = net;
            }
            oci.dns_name = parsed_dns;
        }
        Workload::Kubernetes(_) => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "cloning Kubernetes workloads is not supported",
            ));
        }
    }

    st.workloads.insert(new_id.clone(), cloned.clone());
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    let _ = svc.sync_dnsmasq().await;

    let mut started = false;
    if body.start_now
        && svc
            .workloads
            .start(&new_id, &cloned, &svc.dns_zone, false)
            .await
            .is_ok()
    {
        started = true;
    }

    svc.tasks.record_instant(
        "workload.clone",
        format!("Cloned '{id}' → '{new_id}'"),
        &new_id,
        true,
        if disk_cloned {
            "Instant CoW disk clone committed"
        } else {
            "Cloned workload config committed"
        },
    );
    svc.tasks.notify_state_changed("workloads");

    Ok(Json(serde_json::json!({
        "ok": true,
        "source_id": id,
        "new_id": new_id,
        "disk_cloned": disk_cloned,
        "started": started,
        "message": format!("Cloned '{id}' into '{new_id}'")
    })))
}

/// Saves a VM's current root disk as a reusable Golden Template in `/var/lib/klyro/images/<name>.raw`.
pub(crate) async fn http_save_workload_template(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SaveTemplateBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let slug = sanitize_template_slug(&body.template_name)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let st = svc.raft.state();
    let Some(wk) = st.workloads.get(&id) else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("workload '{id}' not found"),
        ));
    };
    if !matches!(wk, Workload::Vm(_)) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Golden Templates are currently supported for VM workloads",
        ));
    }

    let src_disk = svc.data_dir.join("disks").join(format!("{id}.raw"));
    if !src_disk.is_file() {
        return Err(api_err(
            StatusCode::PRECONDITION_FAILED,
            format!("VM '{id}' has no provisioned root disk yet — start it at least once first"),
        ));
    }
    let filename = format!("{slug}.raw");
    let dst_img = svc.data_dir.join("images").join(&filename);
    if dst_img.exists() && !body.overwrite {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("template '{filename}' already exists (enable overwrite to replace)"),
        ));
    }

    cow_copy_file(&src_disk, &dst_img)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let size_bytes = fs::metadata(&dst_img).map(|m| m.len()).unwrap_or(0);

    svc.tasks.record_instant(
        "workload.template",
        format!("Saved VM '{id}' as golden template '{filename}'"),
        &filename,
        true,
        format!("Exported to {}", dst_img.display()),
    );
    svc.tasks.notify_state_changed("storage");

    Ok(Json(serde_json::json!({
        "ok": true,
        "template_name": filename,
        "size_bytes": size_bytes,
        "message": format!("Saved golden template '{filename}' — now selectable in Create Workload")
    })))
}
