use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::zfs::{
    CreateDatasetRequest, CreateZpoolRequest, clone_zfs_snapshot, create_zfs_dataset,
    create_zfs_snapshot, destroy_zfs_dataset, destroy_zfs_snapshot, destroy_zpool,
    inspect_zfs_overview, rollback_zfs_snapshot, scrub_zpool, spawn_create_zpool,
};
use axum::extract::{Path, State};
use axum::http::{StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct ScrubBody {
    #[serde(default)]
    stop: bool,
}

#[derive(Debug, Deserialize)]
struct CreateSnapBody {
    dataset: String,
    snap_name: String,
}

#[derive(Debug, Deserialize)]
struct RollbackSnapBody {
    snapshot: String,
}

#[derive(Debug, Deserialize)]
struct CloneSnapBody {
    snapshot: String,
    target_dataset: String,
}

pub(crate) fn zfs_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/zfs", get(http_zfs_overview))
        .route("/v1/nas/zfs/pools", post(http_create_zpool))
        .route("/v1/nas/zfs/pools/{name}", delete(http_destroy_zpool))
        .route("/v1/nas/zfs/pools/{name}/scrub", post(http_scrub_zpool))
        .route("/v1/nas/zfs/datasets", post(http_create_dataset))
        .route("/v1/nas/zfs/datasets/{*name}", delete(http_destroy_dataset))
        .route("/v1/nas/zfs/snapshots", post(http_create_snapshot))
        .route("/v1/nas/zfs/snapshots/rollback", post(http_rollback_snapshot))
        .route("/v1/nas/zfs/snapshots/clone", post(http_clone_snapshot))
        .route("/v1/nas/zfs/snapshots/{*name}", delete(http_destroy_snapshot))
}

async fn http_zfs_overview(
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let overview = inspect_zfs_overview().await;
    Ok(Json(serde_json::to_value(overview).unwrap_or_default()))
}

async fn http_create_zpool(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<CreateZpoolRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let task_id = spawn_create_zpool(svc.tasks.clone(), body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "task_id": task_id })))
}

async fn http_destroy_zpool(
    Path(name): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = destroy_zpool(&name)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_scrub_zpool(
    Path(name): Path<String>,
    _auth: super::RequireAdmin,
    Json(body): Json<ScrubBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = scrub_zpool(&name, body.stop)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_create_dataset(
    _auth: super::RequireAdmin,
    Json(body): Json<CreateDatasetRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = create_zfs_dataset(body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_destroy_dataset(
    Path(name): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = destroy_zfs_dataset(&name)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_create_snapshot(
    _auth: super::RequireAdmin,
    Json(body): Json<CreateSnapBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = create_zfs_snapshot(&body.dataset, &body.snap_name)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_rollback_snapshot(
    _auth: super::RequireAdmin,
    Json(body): Json<RollbackSnapBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = rollback_zfs_snapshot(&body.snapshot)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_clone_snapshot(
    _auth: super::RequireAdmin,
    Json(body): Json<CloneSnapBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = clone_zfs_snapshot(&body.snapshot, &body.target_dataset)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_destroy_snapshot(
    Path(name): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = destroy_zfs_snapshot(&name)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}
