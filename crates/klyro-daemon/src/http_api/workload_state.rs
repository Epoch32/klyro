use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use klyro_core::manifest::Workload;
use klyro_core::types::{Hostname, Identifier, NetworkRef};
use klyro_raft::StateCommand;
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub(crate) struct CreateCheckpointBody {
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub include_ram: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct RestoreCheckpointBody {
    #[serde(default = "default_true")]
    pub restart: bool,
}

#[derive(Deserialize)]
pub(crate) struct BranchCheckpointBody {
    pub new_id: String,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub dns_name: Option<String>,
    #[serde(default)]
    pub start_now: bool,
}

fn default_true() -> bool {
    true
}

pub(crate) async fn http_pause_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let msg = svc
        .workloads
        .pause_vm(&id, &wk)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks
        .record_instant("workload.pause", format!("Pause VM '{id}'"), &id, true, &msg);
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "paused": true, "message": msg })))
}

pub(crate) async fn http_resume_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let msg = svc
        .workloads
        .resume_vm(&id, &wk)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks
        .record_instant("workload.resume", format!("Resume VM '{id}'"), &id, true, &msg);
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "paused": false, "message": msg })))
}

pub(crate) async fn http_list_checkpoints(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let checkpoints = svc.workloads.list_checkpoints(&id);
    let paused = svc.workloads.is_vm_paused(&id);
    Ok(Json(serde_json::json!({
        "workload_id": id,
        "paused": paused,
        "checkpoints": checkpoints,
    })))
}

pub(crate) async fn http_create_checkpoint(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<CreateCheckpointBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let rec = svc
        .workloads
        .create_checkpoint(&id, &wk, req.label, req.include_ram)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.checkpoint",
        format!("Checkpoint VM '{id}'"),
        &id,
        true,
        format!(
            "Saved '{}' ({})",
            rec.id,
            if rec.includes_ram { "RAM + Disk" } else { "Disk" }
        ),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::to_value(rec).unwrap_or_default()))
}

pub(crate) async fn http_restore_checkpoint(
    State(svc): State<ControlService>,
    Path((id, ckpt_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Option<Json<RestoreCheckpointBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let restart = body.map(|b| b.restart).unwrap_or(true);
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let rec = svc
        .workloads
        .restore_checkpoint(&id, &wk, &ckpt_id, &svc.dns_zone, restart)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "workload.checkpoint_restore",
        format!("Rewind VM '{id}' to '{ckpt_id}'"),
        &id,
        true,
        format!("Restored checkpoint '{}'", rec.label),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "ok": true, "checkpoint": rec })))
}

pub(crate) async fn http_branch_checkpoint(
    State(svc): State<ControlService>,
    Path((id, ckpt_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<BranchCheckpointBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let new_id = Identifier::parse(body.new_id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid branch ID: {e}")))?;

    let mut st = svc.raft.state();
    if st.workloads.contains_key(new_id.as_str()) {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("workload '{}' already exists", new_id.as_str()),
        ));
    }
    let Some(Workload::Vm(mut forked)) = st.workloads.get(&id).cloned() else {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("VM workload '{id}' not found"),
        ));
    };

    if let Some(net) = body.network.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        forked.network = NetworkRef::parse(net)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid network: {e}")))?;
    }
    forked.dns_name = match body.dns_name.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => Some(
            Hostname::parse(d)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid DNS name: {e}")))?,
        ),
        _ => None,
    };

    let disk_cloned = svc
        .workloads
        .clone_checkpoint_disk(&id, &ckpt_id, new_id.as_str())
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;

    let new_wk = Workload::Vm(forked);
    st.workloads.insert(new_id.as_str().to_string(), new_wk.clone());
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
            .start(new_id.as_str(), &new_wk, &svc.dns_zone, false)
            .await
            .is_ok()
    {
        started = true;
    }

    let msg = format!(
        "Branched VM '{}' from '{}@{}'{}",
        new_id.as_str(),
        id,
        ckpt_id,
        if started { " and started" } else { "" }
    );
    svc.tasks.record_instant(
        "workload.branch",
        format!("Branch VM '{}' -> '{}'", id, new_id.as_str()),
        new_id.as_str(),
        true,
        &msg,
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({
        "ok": true,
        "source_id": id,
        "checkpoint_id": ckpt_id,
        "new_id": new_id.as_str(),
        "disk_cloned": disk_cloned,
        "started": started,
        "message": msg,
    })))
}

pub(crate) async fn http_delete_checkpoint(
    State(svc): State<ControlService>,
    Path((id, ckpt_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.workloads
        .delete_checkpoint(&id, &ckpt_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "deleted": true, "id": ckpt_id })))
}
