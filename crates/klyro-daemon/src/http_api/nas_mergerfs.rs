use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::mergerfs::{
    MergerfsPoolSpec, SnapraidConfig, delete_mergerfs_pool, inspect_pooling_overview,
    mount_mergerfs_pool, save_snapraid_config, spawn_snapraid_action, unmount_mergerfs_pool,
    upsert_mergerfs_pool,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct UpsertMergerfsBody {
    #[serde(flatten)]
    spec: MergerfsPoolSpec,
    #[serde(default = "default_true")]
    mount_now: bool,
}

fn default_true() -> bool {
    true
}

pub(crate) fn pooling_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/pooling", get(http_pooling_overview))
        .route("/v1/nas/pooling/mergerfs", post(http_upsert_mergerfs))
        .route("/v1/nas/pooling/mergerfs/{id}", delete(http_delete_mergerfs))
        .route("/v1/nas/pooling/mergerfs/{id}/mount", post(http_mount_mergerfs))
        .route("/v1/nas/pooling/mergerfs/{id}/unmount", post(http_unmount_mergerfs))
        .route("/v1/nas/pooling/snapraid", put(http_save_snapraid))
        .route("/v1/nas/pooling/snapraid/{action}", post(http_run_snapraid))
}

async fn http_pooling_overview(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let overview = inspect_pooling_overview(&svc.data_dir).await;
    Ok(Json(serde_json::to_value(overview).unwrap_or_default()))
}

async fn http_upsert_mergerfs(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertMergerfsBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let spec = upsert_mergerfs_pool(&svc.data_dir, body.spec, body.mount_now)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "pool": spec })))
}

async fn http_mount_mergerfs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let msg = mount_mergerfs_pool(&svc.data_dir, &id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_unmount_mergerfs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let msg = unmount_mergerfs_pool(&svc.data_dir, &id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_delete_mergerfs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let msg = delete_mergerfs_pool(&svc.data_dir, &id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_save_snapraid(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(cfg): Json<SnapraidConfig>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let conf = save_snapraid_config(&svc.data_dir, cfg)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "conf": conf })))
}

async fn http_run_snapraid(
    State(svc): State<ControlService>,
    Path(action): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_snapraid_action(svc.tasks.clone(), &action)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "task_id": task_id })))
}
