use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::now_unix_ms;
use crate::system::router::{
    PolicyRouteRule, StaticRouteEntry, parse_wg_client_conf, validate_iface_name,
    validate_ipv4_cidr,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

#[derive(Deserialize)]
pub(crate) struct CreateStaticRouteBody {
    pub destination: String,
    pub gateway: String,
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub metric: Option<u32>,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Deserialize)]
pub(crate) struct CreateVpnGatewayBody {
    #[serde(default)]
    pub name: String,
    pub wg_conf: String,
}

#[derive(Deserialize)]
pub(crate) struct CreatePolicyRouteBody {
    pub name: String,
    pub source_cidr: String,
    pub gateway_id: String,
    #[serde(default = "default_true")]
    pub kill_switch: bool,
    #[serde(default = "default_prio")]
    pub priority: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}
fn default_prio() -> u32 {
    1000
}

pub(crate) async fn http_create_static_route(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateStaticRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let destination = validate_ipv4_cidr(&body.destination)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let gw: Ipv4Addr = body
        .gateway
        .trim()
        .parse()
        .map_err(|_| api_err(StatusCode::BAD_REQUEST, "invalid IPv4 gateway address"))?;
    let interface = if body.interface.trim().is_empty() {
        String::new()
    } else {
        validate_iface_name(&body.interface).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
    };
    let summary = format!("Add static route {destination} via {gw}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            cfg.static_routes.push(StaticRouteEntry {
                id: format!("sr-{}", now_unix_ms()),
                destination,
                gateway: gw.to_string(),
                interface,
                metric: body.metric,
                comment: body.comment.trim().to_string(),
                enabled: body.enabled,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_toggle_static_route(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Toggle static route", |cfg| {
            let Some(r) = cfg.static_routes.iter_mut().find(|r| r.id == id) else {
                return Err(format!("static route '{id}' not found"));
            };
            r.enabled = !r.enabled;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_static_route(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete static route", |cfg| {
            let before = cfg.static_routes.len();
            cfg.static_routes.retain(|r| r.id != id);
            if cfg.static_routes.len() == before {
                return Err(format!("static route '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_vpn_gateway(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateVpnGatewayBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Add outbound WireGuard VPN exit gateway", |cfg| {
            let used_tables: BTreeSet<u32> = cfg.vpn_gateways.iter().map(|g| g.table_id).collect();
            let used_ifaces: BTreeSet<&str> =
                cfg.vpn_gateways.iter().map(|g| g.interface.as_str()).collect();
            let table_id = (100u32..=249)
                .find(|t| !used_tables.contains(t))
                .ok_or_else(|| "no free VPN routing tables (100..=249) available".to_string())?;
            let idx = (0u32..150)
                .find(|i| !used_ifaces.contains(format!("wg-exit-{i}").as_str()))
                .ok_or_else(|| "no free wg-exit-* interface slots available".to_string())?;
            let iface = format!("wg-exit-{idx}");
            let gw = parse_wg_client_conf(&body.name, &iface, table_id, &body.wg_conf)?;
            cfg.vpn_gateways.push(gw);
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_toggle_vpn_gateway(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Toggle WireGuard exit gateway", |cfg| {
            let Some(gw) = cfg.vpn_gateways.iter_mut().find(|g| g.id == id) else {
                return Err(format!("VPN gateway '{id}' not found"));
            };
            gw.enabled = !gw.enabled;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_vpn_gateway(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete WireGuard exit gateway", |cfg| {
            let before = cfg.vpn_gateways.len();
            cfg.vpn_gateways.retain(|g| g.id != id);
            if cfg.vpn_gateways.len() == before {
                return Err(format!("VPN gateway '{id}' not found"));
            }
            cfg.policy_routes.retain(|p| p.gateway_id != id);
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_policy_route(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreatePolicyRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let source_cidr = validate_ipv4_cidr(&body.source_cidr)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if !(100..=29999).contains(&body.priority) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "PBR priority must be between 100 and 29999",
        ));
    }
    let summary = format!("Add PBR rule for {source_cidr}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            if !cfg.vpn_gateways.iter().any(|g| g.id == body.gateway_id) {
                return Err(format!("unknown VPN exit gateway '{}'", body.gateway_id));
            }
            cfg.policy_routes.push(PolicyRouteRule {
                id: format!("pbr-{}", now_unix_ms()),
                name: if body.name.trim().is_empty() {
                    source_cidr.clone()
                } else {
                    body.name.trim().to_string()
                },
                source_cidr,
                gateway_id: body.gateway_id,
                kill_switch: body.kill_switch,
                priority: body.priority,
                enabled: body.enabled,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_toggle_policy_route(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Toggle policy route", |cfg| {
            let Some(r) = cfg.policy_routes.iter_mut().find(|r| r.id == id) else {
                return Err(format!("policy route '{id}' not found"));
            };
            r.enabled = !r.enabled;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_policy_route(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete policy route", |cfg| {
            let before = cfg.policy_routes.len();
            cfg.policy_routes.retain(|r| r.id != id);
            if cfg.policy_routes.len() == before {
                return Err(format!("policy route '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}
