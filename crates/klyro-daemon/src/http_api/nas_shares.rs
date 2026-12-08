use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::shares::{
    NasShare, apply_nas_share_configs, delete_nas_share, delete_smb_user, inspect_shares_overview,
    load_shares, upsert_nas_share, upsert_smb_user,
};
use axum::extract::{Path, State};
use axum::http::{StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct SmbUserBody {
    username: String,
    password: String,
}

pub(crate) fn shares_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/shares", get(http_list_shares).post(http_upsert_share))
        .route("/v1/nas/shares/{id}", delete(http_delete_share))
        .route("/v1/nas/shares/apply", post(http_apply_shares))
        .route("/v1/nas/shares/smb-users", post(http_upsert_smb_user))
        .route("/v1/nas/shares/smb-users/{username}", delete(http_delete_smb_user))
}

async fn http_list_shares(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let overview = inspect_shares_overview(&svc.data_dir).await;
    Ok(Json(serde_json::to_value(overview).unwrap_or_default()))
}

async fn http_upsert_share(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<NasShare>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let (share, message) = upsert_nas_share(&svc.data_dir, body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "share": share,
        "message": message
    })))
}

async fn http_delete_share(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let message = delete_nas_share(&svc.data_dir, &id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_apply_shares(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let shares = load_shares(&svc.data_dir);
    let message = apply_nas_share_configs(&shares)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_upsert_smb_user(
    _auth: super::RequireAdmin,
    Json(body): Json<SmbUserBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let message = upsert_smb_user(&body.username, &body.password)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_delete_smb_user(
    Path(username): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let message = delete_smb_user(&username)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
