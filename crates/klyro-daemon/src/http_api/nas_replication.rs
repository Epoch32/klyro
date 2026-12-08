use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::replication::{
    ReplicationJob, delete_replication_job, inspect_replication_overview, spawn_replication_run,
    upsert_replication_job,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct RunJobBody {
    #[serde(default)]
    dry_run: bool,
}

pub(crate) fn replication_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/replication", get(http_list_replication))
        .route("/v1/nas/replication/jobs", post(http_upsert_job))
        .route("/v1/nas/replication/jobs/{id}", delete(http_delete_job))
        .route("/v1/nas/replication/jobs/{id}/run", post(http_run_job))
}

async fn http_list_replication(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let overview = inspect_replication_overview(&svc.data_dir);
    Ok(Json(serde_json::to_value(overview).unwrap_or_default()))
}

async fn http_upsert_job(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ReplicationJob>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let job = upsert_replication_job(&svc.data_dir, body)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "job": job })))
}

async fn http_delete_job(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = delete_replication_job(&svc.data_dir, &id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_run_job(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RunJobBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_replication_run(svc.data_dir.clone(), svc.tasks.clone(), &id, body.dry_run)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "task_id": task_id })))
}
