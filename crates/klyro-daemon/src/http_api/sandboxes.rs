//! HTTP API for Time-Travel Sandboxes (CoW workload forks with TTL auto-incineration).

use super::{ApiErr, RequireAdmin, RequireOperator, RequireViewer, api_err};
use crate::service::ControlService;
use crate::system::sandboxes::{
    ForkSandboxRequest, fork_workload_sandbox, incinerate_sandbox,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;

pub(crate) fn sandboxes_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/sandboxes", get(http_list_sandboxes))
        .route("/v1/workloads/{id}/sandbox", post(http_fork_sandbox))
        .route("/v1/sandboxes/{id}/extend", post(http_extend_sandbox))
        .route("/v1/sandboxes/{id}/promote", post(http_promote_sandbox))
        .route("/v1/sandboxes/{id}", delete(http_incinerate_sandbox))
}

#[derive(Deserialize)]
struct ExtendSandboxBody {
    #[serde(default = "default_extend_minutes")]
    extra_minutes: u32,
}

fn default_extend_minutes() -> u32 {
    60
}

async fn http_list_sandboxes(
    State(svc): State<ControlService>,
    _auth: RequireViewer,
) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "sandboxes": svc.sandboxes.list(),
    }))
}

async fn http_fork_sandbox(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireOperator,
    body: Option<Json<ForkSandboxRequest>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let req = body.map(|b| b.0).unwrap_or(ForkSandboxRequest {
        sandbox_id: None,
        ttl_minutes: 120,
        note: String::new(),
        start_now: true,
        publish_route: false,
        route_hostname: None,
        route_port: None,
    });
    let result = fork_workload_sandbox(&svc, &id, req)
        .await
        .map_err(|e| {
            let status = if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else if e.contains("already exists") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            api_err(status, e)
        })?;
    Ok(Json(serde_json::to_value(result).unwrap_or_default()))
}

async fn http_extend_sandbox(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireOperator,
    body: Option<Json<ExtendSandboxBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let extra = body.map(|b| b.extra_minutes).unwrap_or(60);
    let view = svc
        .sandboxes
        .extend(&id, extra)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.record_instant(
        "sandbox.extend",
        format!("Extended sandbox '{id}' by +{extra}m"),
        &id,
        true,
        format!("{}m remaining", view.remaining_secs / 60),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({ "lease": view })))
}

async fn http_promote_sandbox(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let lease = svc
        .sandboxes
        .promote(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.record_instant(
        "sandbox.promote",
        format!("Promoted sandbox '{id}' to permanent workload"),
        &id,
        true,
        format!("Origin: '{}'", lease.source_id),
    );
    svc.tasks.notify_state_changed("workloads");
    Ok(Json(serde_json::json!({
        "promoted": true,
        "workload_id": id,
        "source_id": lease.source_id,
    })))
}

async fn http_incinerate_sandbox(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let msg = incinerate_sandbox(&svc, &id, "incinerated by operator")
        .await
        .map_err(|e| {
            let status = if e.contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            api_err(status, e)
        })?;
    Ok(Json(serde_json::json!({
        "incinerated": true,
        "workload_id": id,
        "message": msg,
    })))
}
