use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::host_manage::disk_luks::{
    LuksFormatRequest, LuksLockRequest, LuksUnlockRequest, list_luks_volumes, lock_luks_volume,
    spawn_luks_format, unlock_luks_volume,
};
use crate::system::host_manage::disk_ops::{
    DiskFormatRequest, read_disk_io_stats, read_smart_selftest_log, spawn_format_disk,
    trigger_smart_selftest,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct SmartTestBody {
    device: String,
    #[serde(default = "default_short")]
    mode: String,
}

fn default_short() -> String {
    "short".to_string()
}

pub(crate) fn disk_ops_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/host/disks/io", get(http_disk_io))
        .route("/v1/host/disks/format", post(http_format_disk))
        .route("/v1/host/disks/selftest", post(http_trigger_selftest))
        .route("/v1/host/disks/selftest/{dev}", get(http_selftest_log))
        .route("/v1/host/disks/luks", get(http_list_luks))
        .route("/v1/host/disks/luks/format", post(http_luks_format))
        .route("/v1/host/disks/luks/unlock", post(http_luks_unlock))
        .route("/v1/host/disks/luks/lock", post(http_luks_lock))
}

async fn http_disk_io(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = read_disk_io_stats();
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

async fn http_format_disk(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<DiskFormatRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_format_disk(svc.tasks.clone(), body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "task_id": task_id })))
}

async fn http_trigger_selftest(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<SmartTestBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = trigger_smart_selftest(&body.device, &body.mode)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_selftest_log(
    State(svc): State<ControlService>,
    Path(dev): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let device = if dev.starts_with("/dev/") {
        dev
    } else {
        format!("/dev/{dev}")
    };
    let log = read_smart_selftest_log(&device)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::to_value(log).unwrap_or_default()))
}

async fn http_list_luks(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = list_luks_volumes(&svc.data_dir);
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

async fn http_luks_format(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<LuksFormatRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_luks_format(
        svc.tasks.clone(),
        svc.vault.clone(),
        svc.data_dir.clone(),
        body,
    )
    .await
    .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "task_id": task_id })))
}

async fn http_luks_unlock(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<LuksUnlockRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = unlock_luks_volume(&svc.vault, &svc.data_dir, body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_luks_lock(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<LuksLockRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = lock_luks_volume(&svc.data_dir, body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
