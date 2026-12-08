use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::alerts::{AlertRulesConfig, UpsertChannelRequest};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};

pub(crate) fn alerts_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/alerts", get(http_get_alerts))
        .route("/v1/alerts/rules", put(http_update_rules))
        .route("/v1/alerts/channels", post(http_upsert_channel))
        .route("/v1/alerts/channels/{id}", delete(http_delete_channel))
        .route("/v1/alerts/channels/{id}/test", post(http_test_channel))
        .route("/v1/alerts/history", delete(http_clear_history))
}

async fn http_get_alerts(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let ov = svc.alerts.overview();
    Ok(Json(serde_json::json!(ov)))
}

async fn http_update_rules(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<AlertRulesConfig>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let saved = svc
        .alerts
        .update_rules(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "rules": saved })))
}

async fn http_upsert_channel(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<UpsertChannelRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let ch = svc
        .alerts
        .upsert_channel(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "channel": ch })))
}

async fn http_delete_channel(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = svc
        .alerts
        .delete_channel(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_test_channel(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = svc
        .alerts
        .send_test(&id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

async fn http_clear_history(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.alerts
        .clear_history()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
