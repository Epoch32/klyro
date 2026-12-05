use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::host_manage::{
    control_systemd_unit, list_host_packages, list_host_processes, list_systemd_services,
    signal_host_process, spawn_apt_manage, spawn_apt_refresh, spawn_apt_upgrade,
    trigger_host_power, unit_journal_logs,
};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use nexus_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct JournalQuery {
    #[serde(default = "default_journal_lines")]
    lines: usize,
}

fn default_journal_lines() -> usize {
    120
}

#[derive(Deserialize, Default)]
pub(crate) struct AptUpgradeBody {
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    full_upgrade: bool,
}

#[derive(Deserialize)]
pub(crate) struct AptManageBody {
    action: String,
    #[serde(default)]
    packages: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct ProcessSignalBody {
    #[serde(default = "default_signal")]
    signal: String,
}

fn default_signal() -> String {
    "TERM".into()
}

#[derive(Deserialize)]
pub(crate) struct HostPowerBody {
    action: String,
}

pub(crate) async fn http_list_systemd(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let services = list_systemd_services()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "services": services })))
}

pub(crate) async fn http_control_systemd(
    State(svc): State<ControlService>,
    Path((unit, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = control_systemd_unit(&svc.tasks, &unit, &action)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

pub(crate) async fn http_systemd_logs(
    State(svc): State<ControlService>,
    Path(unit): Path<String>,
    Query(q): Query<JournalQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let logs = unit_journal_logs(&unit, q.lines)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "unit": unit, "logs": logs })))
}

pub(crate) async fn http_list_packages(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = list_host_packages()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_refresh_packages(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_apt_refresh(svc.tasks.clone());
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_upgrade_packages(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    body: Option<Json<AptUpgradeBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let task_id = spawn_apt_upgrade(svc.tasks.clone(), req.packages, req.full_upgrade)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_manage_packages(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<AptManageBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_apt_manage(svc.tasks.clone(), &body.action, body.packages)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_list_processes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let processes = list_host_processes()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "processes": processes })))
}

pub(crate) async fn http_signal_process(
    State(svc): State<ControlService>,
    Path(pid): Path<i32>,
    headers: HeaderMap,
    Json(body): Json<ProcessSignalBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = signal_host_process(&svc.tasks, pid, &body.signal)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

pub(crate) async fn http_host_power(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<HostPowerBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = trigger_host_power(&svc.tasks, &body.action)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
