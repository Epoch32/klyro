use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpdateWireGuardConfigBody {
    enabled: bool,
    endpoint: String,
    #[serde(default = "default_port")]
    listen_port: u16,
    #[serde(default = "default_dns")]
    dns_server: String,
}

fn default_port() -> u16 {
    51820
}
fn default_dns() -> String {
    "10.88.0.1".into()
}

#[derive(Deserialize)]
pub(crate) struct CreateWireGuardPeerBody {
    name: String,
    #[serde(default = "default_mode")]
    tunnel_mode: String,
}

fn default_mode() -> String {
    "split".into()
}

fn collect_sdn_cidrs(svc: &ControlService) -> Vec<String> {
    svc.workloads
        .ipam()
        .snapshot()
        .into_values()
        .map(|p| p.cidr())
        .collect()
}

pub(crate) async fn http_get_wireguard(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let default_dom = svc.routes.default_base_domain();
    let cidrs = collect_sdn_cidrs(&svc);
    let snap = svc.wireguard.snapshot(default_dom.as_deref(), &cidrs).await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_update_wireguard_config(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateWireGuardConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.wireguard
        .update_config(body.enabled, body.endpoint, body.listen_port, body.dns_server)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "vpn.wireguard.config",
        format!(
            "WireGuard VPN {}",
            if body.enabled { "enabled" } else { "disabled" }
        ),
        "wg0",
        true,
        format!("Applied WireGuard config (UDP {})", body.listen_port),
    );
    svc.tasks.notify_state_changed("networking");
    let default_dom = svc.routes.default_base_domain();
    let cidrs = collect_sdn_cidrs(&svc);
    let snap = svc.wireguard.snapshot(default_dom.as_deref(), &cidrs).await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_wireguard_peer(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateWireGuardPeerBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let default_dom = svc.routes.default_base_domain();
    let cidrs = collect_sdn_cidrs(&svc);
    let bundle = svc
        .wireguard
        .create_peer(body.name, body.tunnel_mode, default_dom.as_deref(), &cidrs)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = svc.sync_dnsmasq().await;
    svc.tasks.record_instant(
        "vpn.wireguard.peer",
        format!("Added WireGuard device '{}'", bundle.peer.name),
        &bundle.peer.id,
        true,
        format!("Assigned {} ({})", bundle.peer.assigned_ip, bundle.peer.tunnel_mode),
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::to_value(bundle).unwrap_or_default()))
}

pub(crate) async fn http_toggle_wireguard_peer(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let enabled = svc
        .wireguard
        .toggle_peer(&id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "id": id, "enabled": enabled })))
}

pub(crate) async fn http_delete_wireguard_peer(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.wireguard
        .delete_peer(&id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.record_instant(
        "vpn.wireguard.revoke",
        format!("Revoked WireGuard peer '{id}'"),
        &id,
        true,
        "Removed peer from wg0",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}
