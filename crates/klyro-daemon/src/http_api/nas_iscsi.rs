use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::iscsi::{
    UpsertIscsiTargetRequest, apply_all_iscsi_targets, delete_iscsi_target, inspect_iscsi_overview,
    upsert_iscsi_target,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use klyro_auth::Role;

pub(crate) fn iscsi_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/iscsi", get(http_list_iscsi))
        .route("/v1/nas/iscsi/targets", post(http_upsert_iscsi))
        .route("/v1/nas/iscsi/targets/{id}", delete(http_delete_iscsi))
        .route("/v1/nas/iscsi/apply", post(http_apply_iscsi))
}

async fn http_list_iscsi(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let overview = inspect_iscsi_overview(&svc.data_dir);
    Ok(Json(serde_json::to_value(overview).unwrap_or_default()))
}

async fn http_upsert_iscsi(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertIscsiTargetRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (target, message) = upsert_iscsi_target(&svc.data_dir, &svc.vault, body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "target": target,
        "message": message
    })))
}

async fn http_delete_iscsi(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = delete_iscsi_target(&svc.data_dir, &id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_apply_iscsi(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = apply_all_iscsi_targets(&svc.data_dir, &svc.vault)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
