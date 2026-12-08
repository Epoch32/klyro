use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use klyro_core::manifest::Workload;
use klyro_core::types::{Hostname, Identifier, NetworkRef};
use klyro_raft::StateCommand;
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub(crate) struct CreateCheckpointBody {
    #[serde(default)]
    pub label: String,
    #[serde(default = "klyro_core::default_true")]
    pub include_ram: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct RestoreCheckpointBody {
    #[serde(default = "klyro_core::default_true")]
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


pub(crate) async fn http_pause_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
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

pub(crate) async fn http_sleep_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<super::workloads::HttpWorkload>, ApiErr> {
    let summary = svc.sleep_workload_op(&id).await.map_err(|err| match err {
        crate::service::WorkloadOpErr::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        crate::service::WorkloadOpErr::Failed(m) => api_err(StatusCode::PRECONDITION_FAILED, m),
    })?;
    Ok(Json(super::workloads::to_http_workload(summary)))
}

pub(crate) async fn http_wake_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<super::workloads::HttpWorkload>, ApiErr> {
    let summary = svc.wake_workload_op(&id).await.map_err(|err| match err {
        crate::service::WorkloadOpErr::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        crate::service::WorkloadOpErr::Failed(m) => api_err(StatusCode::PRECONDITION_FAILED, m),
    })?;
    Ok(Json(super::workloads::to_http_workload(summary)))
}

pub(crate) async fn http_get_sleep_policy(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<Json<crate::workloads::sleep::SleepPolicy>, ApiErr> {
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    Ok(Json(svc.workloads.sleep_policy(&id)))
}

pub(crate) async fn http_update_sleep_policy(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    Json(body): Json<crate::workloads::sleep::SleepPolicy>,
) -> Result<Json<crate::workloads::sleep::SleepPolicy>, ApiErr> {
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let saved = svc
        .workloads
        .set_sleep_policy(&id, body)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.record_instant(
        "workload.sleep_policy",
        format!("Update sleep policy for '{id}'"),
        &id,
        true,
        format!(
            "Wake-on-packet: {}, idle auto-sleep: {}",
            if saved.wake_on_packet { "on" } else { "off" },
            saved
                .idle_sleep_mins
                .map(|m| format!("{m}m"))
                .unwrap_or_else(|| "off".into())
        ),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(saved))
}

pub(crate) async fn http_list_checkpoints(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireOperator,
    body: Option<Json<CreateCheckpointBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireAdmin,
    body: Option<Json<RestoreCheckpointBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireOperator,
    Json(body): Json<BranchCheckpointBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let new_id = Identifier::parse(body.new_id.trim())
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("invalid branch ID: {e}")))?;

    let mut st = (*svc.raft.state()).clone();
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
    svc.sync_workload_dns(&svc.raft.state());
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
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.workloads
        .delete_checkpoint(&id, &ckpt_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "deleted": true, "id": ckpt_id })))
}
