use super::{ApiErr, ControlService, api_err};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use klyro_auth::{CreateGuestPassRequest, PassScope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PairStatus {
    Pending,
    Approved,
    Denied,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CarPairRecord {
    pub id: String,
    pub code: String,
    pub device_name: String,
    pub status: PairStatus,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CarPairRequestBody {
    pub device_name: Option<String>,
}

fn pair_store() -> &'static RwLock<BTreeMap<String, CarPairRecord>> {
    static STORE: OnceLock<RwLock<BTreeMap<String, CarPairRecord>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(BTreeMap::new()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn car_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/passes/{id}/car/heartbeat", post(http_car_heartbeat))
        .route("/v1/passes/{id}/car/status", get(http_car_status))
        .route(
            "/v1/passes/{id}/car/workloads/{wid}/wake",
            post(http_car_wake_workload),
        )
        .route("/v1/car/pair/request", post(http_car_pair_request))
        .route("/v1/car/pair/{id}", get(http_car_pair_poll))
        .route("/v1/car/pair", get(http_car_pair_list))
        .route("/v1/car/pair/{id}/approve", post(http_car_pair_approve))
        .route("/v1/car/pair/{id}/deny", post(http_car_pair_deny))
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

async fn http_car_pair_request(
    Json(body): Json<CarPairRequestBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let now = now_ms();
    let hex = klyro_auth::passes::generate_pass_hex(8);
    let id = format!("cpair-{hex}");
    let num = u32::from_str_radix(&hex[..6], 16).unwrap_or(123456) % 1_000_000;
    let code = format!("{num:06}");
    let device_name = body
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Klyro Car (Pi 5)")
        .to_string();

    let rec = CarPairRecord {
        id: id.clone(),
        code: code.clone(),
        device_name,
        status: PairStatus::Pending,
        created_at_ms: now,
        expires_at_ms: now + 10 * 60 * 1000,
        pass_id: None,
        pass_secret: None,
    };

    let mut guard = pair_store().write().await;
    guard.retain(|_, r| r.expires_at_ms > now);
    if guard.len() >= 20 {
        return Err(api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "too many pending car pairing requests",
        ));
    }
    guard.insert(id.clone(), rec);
    Ok(Json(serde_json::json!({
        "request_id": id,
        "code": code,
        "expires_at_ms": now + 10 * 60 * 1000,
    })))
}

async fn http_car_pair_poll(Path(id): Path<String>) -> Result<Json<serde_json::Value>, ApiErr> {
    let now = now_ms();
    let guard = pair_store().read().await;
    let rec = guard
        .get(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "pairing request not found"))?;
    if rec.expires_at_ms <= now {
        return Ok(Json(serde_json::json!({ "status": "expired" })));
    }
    Ok(Json(serde_json::json!({
        "status": rec.status,
        "pass_id": rec.pass_id,
        "pass_secret": rec.pass_secret,
    })))
}

async fn http_car_pair_list(
    _auth: super::RequireAdmin,
) -> Json<serde_json::Value> {
    let now = now_ms();
    let mut guard = pair_store().write().await;
    guard.retain(|_, r| r.expires_at_ms > now);
    let pending: Vec<CarPairRecord> = guard
        .values()
        .filter(|r| matches!(r.status, PairStatus::Pending))
        .cloned()
        .collect();
    Json(serde_json::json!({ "requests": pending }))
}

async fn http_car_pair_approve(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let now = now_ms();
    let mut guard = pair_store().write().await;
    let rec = guard
        .get_mut(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "pairing request not found"))?;
    if rec.expires_at_ms <= now {
        return Err(api_err(StatusCode::GONE, "pairing request expired"));
    }
    if !matches!(rec.status, PairStatus::Pending) {
        return Err(api_err(StatusCode::CONFLICT, "pairing request already resolved"));
    }
    let pass = svc
        .passes
        .create(CreateGuestPassRequest {
            label: rec.device_name.clone(),
            scope: PassScope::CarDevice {
                allow_vm_wake: true,
                allow_dashcam_upload: false,
            },
            pin: None,
            expires_in_hours: None,
            max_uses: None,
        })
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    rec.status = PairStatus::Approved;
    rec.pass_id = Some(pass.id.clone());
    rec.pass_secret = Some(pass.secret.clone());
    Ok(Json(serde_json::json!({ "ok": true, "pass": pass })))
}

async fn http_car_pair_deny(
    Path(id): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let mut guard = pair_store().write().await;
    let rec = guard
        .get_mut(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "pairing request not found"))?;
    rec.status = PairStatus::Denied;
    Ok(Json(serde_json::json!({ "ok": true })))
}
