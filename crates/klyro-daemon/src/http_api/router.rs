use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::now_unix_ms;
use crate::system::router::{
    NetworkZone, VlanBridgeConfig, ZonePolicyRule, apply::teardown_vlan_bridge,
    nft::cidr_to_network, validate_iface_name, validate_ipv4_cidr,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpsertVlanBody {
    pub name: String,
    pub bridge_name: String,
    #[serde(default)]
    pub parent_iface: String,
    #[serde(default)]
    pub vlan_id: Option<u16>,
    pub cidr: String,
    pub zone: String,
    #[serde(default = "klyro_core::default_true")]
    pub nat_masquerade: bool,
    #[serde(default)]
    pub dhcp_enabled: bool,
    #[serde(default)]
    pub dhcp_range_start: String,
    #[serde(default)]
    pub dhcp_range_end: String,
    #[serde(default = "default_lease")]
    pub dhcp_lease_time: String,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
}

#[derive(Deserialize)]
pub(crate) struct UpdateVlanBody {
    pub name: String,
    pub cidr: String,
    pub zone: String,
    pub nat_masquerade: bool,
    #[serde(default)]
    pub dhcp_enabled: bool,
    #[serde(default)]
    pub dhcp_range_start: String,
    #[serde(default)]
    pub dhcp_range_end: String,
    #[serde(default = "default_lease")]
    pub dhcp_lease_time: String,
    pub enabled: bool,
}

#[derive(Deserialize)]
pub(crate) struct CreateZoneBody {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub interfaces: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct UpdateZoneBody {
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub interfaces: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct CreateZonePolicyBody {
    pub from_zone: String,
    pub to_zone: String,
    pub action: String,
    #[serde(default = "default_any")]
    pub protocol: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default = "klyro_core::default_true")]
    pub replace_wildcard: bool,
}

fn default_any() -> String {
    "any".into()
}
fn default_lease() -> String {
    "12h".into()
}

fn validate_port_spec(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    if let Some((a, b)) = s.split_once('-') {
        let start: u16 = a.trim().parse().map_err(|_| format!("invalid port '{a}'"))?;
        let end: u16 = b.trim().parse().map_err(|_| format!("invalid port '{b}'"))?;
        if start == 0 || end < start {
            return Err(format!("invalid port range '{s}'"));
        }
        return Ok(format!("{start}-{end}"));
    }
    let p: u16 = s.parse().map_err(|_| format!("invalid port '{s}'"))?;
    if p == 0 {
        return Err("port must be 1..=65535".into());
    }
    Ok(p.to_string())
}

fn sanitize_zone_id(raw: &str) -> Result<String, String> {
    let id = raw.trim().to_ascii_lowercase();
    if id.is_empty()
        || id.len() > 24
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err("zone ID must be 1..=24 lowercase letters, digits, '-', or '_'".into());
    }
    Ok(id)
}

pub(crate) async fn http_get_router(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = svc.net_router.snapshot().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_validate_router(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (ok, errors, rendered_nft) = svc.net_router.validate_current();
    Ok(Json(serde_json::json!({
        "ok": ok,
        "errors": errors,
        "rendered_nft": rendered_nft,
    })))
}

pub(crate) async fn http_apply_router(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Re-apply native router state", |_| Ok(()))
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_router_vlan(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertVlanBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let bridge_name = validate_iface_name(&body.bridge_name)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let cidr =
        validate_ipv4_cidr(&body.cidr).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let parent_iface = if body.parent_iface.trim().is_empty() {
        String::new()
    } else {
        validate_iface_name(&body.parent_iface).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
    };
    if let Some(vid) = body.vlan_id {
        if !(1..=4094).contains(&vid) {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "VLAN ID must be between 1 and 4094",
            ));
        }
        if parent_iface.is_empty() {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "802.1Q VLAN tag requires a parent physical interface",
            ));
        }
    }
    let name = if body.name.trim().is_empty() {
        bridge_name.clone()
    } else {
        body.name.trim().to_string()
    };
    let summary = format!("Create VLAN/bridge {bridge_name} ({cidr})");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            if !cfg.zones.iter().any(|z| z.id == body.zone) {
                return Err(format!("unknown security zone '{}'", body.zone));
            }
            if cfg.vlans.iter().any(|v| v.bridge_name == bridge_name) {
                return Err(format!("bridge '{bridge_name}' already exists"));
            }
            let new_net = cidr_to_network(&cidr);
            if body.enabled
                && let Some(clash) = cfg
                    .vlans
                    .iter()
                    .find(|v| v.enabled && cidr_to_network(&v.cidr) == new_net)
            {
                return Err(format!(
                    "subnet {new_net} is already assigned to bridge '{}' — pick a distinct subnet",
                    clash.bridge_name
                ));
            }
            cfg.vlans.push(VlanBridgeConfig {
                id: format!("vlan-{}", now_unix_ms()),
                name,
                bridge_name,
                parent_iface,
                vlan_id: body.vlan_id,
                cidr,
                zone: body.zone,
                nat_masquerade: body.nat_masquerade,
                dhcp_enabled: body.dhcp_enabled,
                dhcp_range_start: body.dhcp_range_start.trim().to_string(),
                dhcp_range_end: body.dhcp_range_end.trim().to_string(),
                dhcp_lease_time: if body.dhcp_lease_time.trim().is_empty() {
                    "12h".into()
                } else {
                    body.dhcp_lease_time.trim().to_string()
                },
                enabled: body.enabled,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.workloads
        .sync_vlan_bridges(&svc.net_router.config().vlans);
    let _ = svc.sync_dnsmasq().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_update_router_vlan(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateVlanBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let cidr =
        validate_ipv4_cidr(&body.cidr).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let summary = format!("Update VLAN/bridge {id}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            if !cfg.zones.iter().any(|z| z.id == body.zone) {
                return Err(format!("unknown security zone '{}'", body.zone));
            }
            let new_net = cidr_to_network(&cidr);
            if body.enabled
                && let Some(clash) = cfg
                    .vlans
                    .iter()
                    .find(|v| v.id != id && v.enabled && cidr_to_network(&v.cidr) == new_net)
            {
                return Err(format!(
                    "subnet {new_net} is already assigned to bridge '{}' — pick a distinct subnet",
                    clash.bridge_name
                ));
            }
            let Some(v) = cfg.vlans.iter_mut().find(|v| v.id == id) else {
                return Err(format!("VLAN/bridge '{id}' not found"));
            };
            if !body.name.trim().is_empty() {
                v.name = body.name.trim().to_string();
            }
            v.cidr = cidr;
            v.zone = body.zone;
            v.nat_masquerade = body.nat_masquerade;
            v.dhcp_enabled = body.dhcp_enabled;
            v.dhcp_range_start = body.dhcp_range_start.trim().to_string();
            v.dhcp_range_end = body.dhcp_range_end.trim().to_string();
            v.dhcp_lease_time = if body.dhcp_lease_time.trim().is_empty() {
                "12h".into()
            } else {
                body.dhcp_lease_time.trim().to_string()
            };
            v.enabled = body.enabled;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.workloads
        .sync_vlan_bridges(&svc.net_router.config().vlans);
    let _ = svc.sync_dnsmasq().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_router_vlan(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let removed = svc
        .net_router
        .config()
        .vlans
        .into_iter()
        .find(|v| v.id == id);
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete VLAN/bridge", |cfg| {
            let before = cfg.vlans.len();
            cfg.vlans.retain(|v| v.id != id);
            if cfg.vlans.len() == before {
                return Err(format!("VLAN/bridge '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    if let Some(v) = removed {
        teardown_vlan_bridge(&v).await;
    }
    svc.workloads
        .sync_vlan_bridges(&svc.net_router.config().vlans);
    let _ = svc.sync_dnsmasq().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_router_zone(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateZoneBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let id = sanitize_zone_id(&body.id).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let mut ifaces = Vec::new();
    for raw in &body.interfaces {
        if !raw.trim().is_empty() {
            ifaces.push(
                validate_iface_name(raw).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
            );
        }
    }
    let label = if body.label.trim().is_empty() {
        id.to_uppercase()
    } else {
        body.label.trim().to_string()
    };
    let summary = format!("Create security zone {id}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            if cfg.zones.iter().any(|z| z.id == id) {
                return Err(format!("zone '{id}' already exists"));
            }
            cfg.zones.push(NetworkZone {
                id,
                label,
                description: body.description.trim().to_string(),
                interfaces: ifaces,
                builtin: false,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_update_router_zone(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateZoneBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut ifaces = Vec::new();
    for raw in &body.interfaces {
        if !raw.trim().is_empty() {
            ifaces.push(
                validate_iface_name(raw).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?,
            );
        }
    }
    let summary = format!("Update security zone {id}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            let Some(z) = cfg.zones.iter_mut().find(|z| z.id == id) else {
                return Err(format!("zone '{id}' not found"));
            };
            if !body.label.trim().is_empty() {
                z.label = body.label.trim().to_string();
            }
            z.description = body.description.trim().to_string();
            z.interfaces = ifaces;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_router_zone(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete security zone", |cfg| {
            let Some(z) = cfg.zones.iter().find(|z| z.id == id) else {
                return Err(format!("zone '{id}' not found"));
            };
            if z.builtin {
                return Err(format!("built-in zone '{id}' cannot be deleted"));
            }
            cfg.zones.retain(|z| z.id != id);
            cfg.zone_policies
                .retain(|p| p.from_zone != id && p.to_zone != id);
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_zone_policy(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateZonePolicyBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let action = body.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "allow" | "drop" | "established_only") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "action must be allow, drop, or established_only",
        ));
    }
    let protocol = body.protocol.trim().to_ascii_lowercase();
    if !matches!(protocol.as_str(), "any" | "tcp" | "udp" | "both" | "icmp") {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "protocol must be any, tcp, udp, both, or icmp",
        ));
    }
    let port = validate_port_spec(&body.port).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let summary = format!("Zone policy {} -> {} ({action})", body.from_zone, body.to_zone);
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            if !cfg.zones.iter().any(|z| z.id == body.from_zone)
                || !cfg.zones.iter().any(|z| z.id == body.to_zone)
            {
                return Err("unknown source or destination security zone".into());
            }
            let is_wildcard = protocol == "any" && port.is_empty();
            if is_wildcard && body.replace_wildcard {
                cfg.zone_policies.retain(|p| {
                    !(p.from_zone == body.from_zone
                        && p.to_zone == body.to_zone
                        && p.protocol == "any"
                        && p.port.is_empty())
                });
            }
            cfg.zone_policies.push(ZonePolicyRule {
                id: format!("zp-{}", now_unix_ms()),
                from_zone: body.from_zone,
                to_zone: body.to_zone,
                action,
                protocol,
                port,
                comment: body.comment.trim().to_string(),
                enabled: body.enabled,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_zone_policy(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete zone policy rule", |cfg| {
            let before = cfg.zone_policies.len();
            cfg.zone_policies.retain(|p| p.id != id);
            if cfg.zone_policies.len() == before {
                return Err(format!("zone policy '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}
