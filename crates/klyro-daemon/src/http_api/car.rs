use super::{ApiErr, ControlService, api_err};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use klyro_auth::PassScope;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize)]
pub(crate) struct CarHeartbeatRequest {
    pub driver_present: bool,
    pub locked: bool,
    pub network_mode: String,
    pub rssi_dbm: Option<i32>,
    pub soc_temp_c: Option<f32>,
}

#[derive(Debug, Serialize)]
pub(crate) struct CarWorkloadSummary {
    pub id: String,
    pub state: String,
    pub sleeping: bool,
}

pub(crate) fn car_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/passes/{id}/car/heartbeat", post(http_car_heartbeat))
        .route("/v1/passes/{id}/car/status", get(http_car_status))
        .route(
            "/v1/passes/{id}/car/workloads/{wid}/wake",
            post(http_car_wake_workload),
        )
}

fn bearer_token(headers: &HeaderMap) -> Result<&str, ApiErr> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| api_err(StatusCode::UNAUTHORIZED, "missing Authorization header"))?;
    raw.strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| api_err(StatusCode::UNAUTHORIZED, "expected Bearer token"))
}

fn verify_car_pass(
    svc: &ControlService,
    pass_id: &str,
    headers: &HeaderMap,
    require_vm_wake: bool,
) -> Result<(), ApiErr> {
    let token = bearer_token(headers)?;
    let claims = svc
        .passes
        .verify_session(token, |s| matches!(s, PassScope::CarDevice { .. }))
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;
    if claims.pass_id != pass_id {
        return Err(api_err(StatusCode::FORBIDDEN, "pass_id mismatch"));
    }
    if require_vm_wake
        && !matches!(
            claims.scope,
            PassScope::CarDevice {
                allow_vm_wake: true,
                ..
            }
        )
    {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "car pass does not permit VM wake",
        ));
    }
    Ok(())
}

async fn http_car_heartbeat(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CarHeartbeatRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    verify_car_pass(&svc, &id, &headers, false)?;
    tracing::debug!(
        pass_id = %id,
        driver_present = body.driver_present,
        locked = body.locked,
        network_mode = %body.network_mode,
        rssi_dbm = ?body.rssi_dbm,
        soc_temp_c = ?body.soc_temp_c,
        "car companion heartbeat"
    );
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(Json(serde_json::json!({
        "ok": true,
        "server_time_ms": now_ms,
    })))
}

async fn http_car_status(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    verify_car_pass(&svc, &id, &headers, false)?;
    let state = svc.raft.state();
    let mut workloads = Vec::with_capacity(state.workloads.len());
    for (wid, w) in &state.workloads {
        if let Ok(s) = svc.workloads.summary(wid, w) {
            workloads.push(CarWorkloadSummary {
                id: wid.clone(),
                state: format!("{:?}", s.state).to_lowercase(),
                sleeping: s.sleeping,
            });
        }
    }
    Ok(Json(serde_json::json!({
        "ok": true,
        "workloads": workloads,
    })))
}

async fn http_car_wake_workload(
    State(svc): State<ControlService>,
    Path((id, wid)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    verify_car_pass(&svc, &id, &headers, true)?;
    let summary = svc.wake_workload_op(&wid).await.map_err(|err| match err {
        crate::service::WorkloadOpErr::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        crate::service::WorkloadOpErr::Failed(m) => api_err(StatusCode::PRECONDITION_FAILED, m),
    })?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "workload": super::workloads::to_http_workload(summary),
    })))
}
