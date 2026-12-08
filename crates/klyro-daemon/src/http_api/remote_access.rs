use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::remote::ddns::{
    UpsertDdnsRequest, delete_ddns_record, detect_public_ipv4, list_ddns_views, sync_ddns_entry,
    upsert_ddns_record,
};
use crate::system::remote::tunnels::{
    CloudflaredUpdateRequest, TailscaleUpRequest, inspect_cloudflared_status,
    inspect_tailscale_status, run_tailscale_down, run_tailscale_up, update_cloudflared,
};
use crate::system::remote::wol::{
    WolDevice, delete_wol_device, load_wol_devices, upsert_wol_device, wake_wol_device,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use klyro_auth::Role;

pub(crate) fn remote_access_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/remote/overview", get(http_remote_overview))
        .route("/v1/remote/ddns", post(http_upsert_ddns))
        .route("/v1/remote/ddns/{id}", delete(http_delete_ddns))
        .route("/v1/remote/ddns/{id}/sync", post(http_sync_ddns))
        .route("/v1/remote/tunnel", put(http_update_tunnel))
        .route("/v1/remote/tailscale/up", post(http_tailscale_up))
        .route("/v1/remote/tailscale/down", post(http_tailscale_down))
        .route("/v1/remote/wol", post(http_upsert_wol))
        .route("/v1/remote/wol/{id}", delete(http_delete_wol))
        .route("/v1/remote/wol/{id}/wake", post(http_wake_wol))
}

async fn http_remote_overview(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (public_ip, cloudflared, tailscale) = tokio::join!(
        detect_public_ipv4(),
        inspect_cloudflared_status(&svc.data_dir),
        inspect_tailscale_status()
    );
    let ddns = list_ddns_views(&svc.data_dir);
    let wol_devices = load_wol_devices(&svc.data_dir);
    Ok(Json(serde_json::json!({
        "public_ip": public_ip,
        "ddns": ddns,
        "cloudflared": cloudflared,
        "tailscale": tailscale,
        "wol_devices": wol_devices
    })))
}

async fn http_upsert_ddns(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertDdnsRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let entry = upsert_ddns_record(&svc.data_dir, &svc.vault, body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "entry": entry })))
}

async fn http_delete_ddns(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = delete_ddns_record(&svc.data_dir, &id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_sync_ddns(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let entry = sync_ddns_entry(&svc.data_dir, &svc.vault, &id, true)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "entry": entry })))
}

async fn http_update_tunnel(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CloudflaredUpdateRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let status = update_cloudflared(&svc.data_dir, &svc.vault, body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "cloudflared": status })))
}

async fn http_tailscale_up(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<TailscaleUpRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let status = run_tailscale_up(body)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "tailscale": status })))
}

async fn http_tailscale_down(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let status = run_tailscale_down()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "tailscale": status })))
}

async fn http_upsert_wol(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<WolDevice>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let device = upsert_wol_device(&svc.data_dir, body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "device": device })))
}

async fn http_delete_wol(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let message = delete_wol_device(&svc.data_dir, &id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_wake_wol(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let message = wake_wol_device(&svc.data_dir, &id)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
