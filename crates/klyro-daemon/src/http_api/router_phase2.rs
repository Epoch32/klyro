use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::now_unix_ms;
use crate::system::router::diagnostics::{
    capture_pcap, drop_conntrack_flow, list_conntrack_flows,
};
use crate::system::router::qos::teardown_qos_iface;
use crate::system::router::{
    DhcpReservation, QosRule, validate_iface_name, validate_mac_addr,
};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use klyro_auth::Role;
use serde::Deserialize;
use std::net::Ipv4Addr;

#[derive(Deserialize)]
pub(crate) struct CreateDhcpReservationBody {
    pub mac: String,
    pub ip: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub comment: String,
}

#[derive(Deserialize)]
pub(crate) struct CreateQosRuleBody {
    pub interface: String,
    pub bandwidth_mbps: u32,
    #[serde(default = "default_diffserv")]
    pub diffserv: String,
    #[serde(default = "default_true")]
    pub nat_aware: bool,
    #[serde(default)]
    pub wash: bool,
    #[serde(default)]
    pub ack_filter: bool,
    #[serde(default)]
    pub comment: String,
}

#[derive(Deserialize)]
pub(crate) struct ConntrackQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default = "default_ct_limit")]
    pub limit: usize,
}

#[derive(Deserialize)]
pub(crate) struct DropConntrackBody {
    pub protocol: String,
    pub src_ip: String,
    pub dst_ip: String,
    #[serde(default)]
    pub src_port: Option<u16>,
    #[serde(default)]
    pub dst_port: Option<u16>,
}

#[derive(Deserialize)]
pub(crate) struct CapturePcapBody {
    pub interface: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default = "default_cap_secs")]
    pub duration_secs: u64,
    #[serde(default = "default_cap_pkts")]
    pub max_packets: u32,
}

fn default_true() -> bool {
    true
}
fn default_diffserv() -> String {
    "diffserv4".into()
}
fn default_ct_limit() -> usize {
    200
}
fn default_cap_secs() -> u64 {
    5
}
fn default_cap_pkts() -> u32 {
    500
}

pub(crate) async fn http_list_dhcp_leases(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let leases = svc.dnsmasq.read_active_leases();
    Ok(Json(serde_json::json!({ "leases": leases })))
}

pub(crate) async fn http_create_dhcp_reservation(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateDhcpReservationBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mac = validate_mac_addr(&body.mac).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let ip: Ipv4Addr = body
        .ip
        .trim()
        .parse()
        .map_err(|_| api_err(StatusCode::BAD_REQUEST, "invalid IPv4 address"))?;
    let summary = format!("Add static DHCP lease {mac} -> {ip}");
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            cfg.dhcp_reservations.retain(|r| r.mac != mac);
            cfg.dhcp_reservations.push(DhcpReservation {
                id: format!("dhcp-{}", now_unix_ms()),
                mac,
                ip: ip.to_string(),
                hostname: body.hostname.trim().to_string(),
                comment: body.comment.trim().to_string(),
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let _ = svc.sync_dnsmasq().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_dhcp_reservation(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Delete static DHCP reservation", |cfg| {
            let before = cfg.dhcp_reservations.len();
            cfg.dhcp_reservations.retain(|r| r.id != id);
            if cfg.dhcp_reservations.len() == before {
                return Err(format!("DHCP reservation '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let _ = svc.sync_dnsmasq().await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_qos_rule(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateQosRuleBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let iface =
        validate_iface_name(&body.interface).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if !(1..=100_000).contains(&body.bandwidth_mbps) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "bandwidth_mbps must be between 1 and 100000",
        ));
    }
    let diffserv = match body.diffserv.trim().to_ascii_lowercase().as_str() {
        "besteffort" => "besteffort",
        "diffserv3" => "diffserv3",
        "diffserv8" => "diffserv8",
        _ => "diffserv4",
    }
    .to_string();
    let summary = format!("Configure CAKE QoS on {iface} ({} Mbps)", body.bandwidth_mbps);
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, &summary, |cfg| {
            cfg.qos_rules.retain(|r| r.interface != iface);
            cfg.qos_rules.push(QosRule {
                id: format!("qos-{}", now_unix_ms()),
                interface: iface,
                bandwidth_mbps: body.bandwidth_mbps,
                diffserv,
                nat_aware: body.nat_aware,
                wash: body.wash,
                ack_filter: body.ack_filter,
                comment: body.comment.trim().to_string(),
                enabled: true,
            });
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_toggle_qos_rule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Toggle CAKE QoS shaper", |cfg| {
            let Some(r) = cfg.qos_rules.iter_mut().find(|r| r.id == id) else {
                return Err(format!("QoS rule '{id}' not found"));
            };
            r.enabled = !r.enabled;
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_qos_rule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let removed_iface = svc
        .net_router
        .config()
        .qos_rules
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.interface);
    let snap = svc
        .net_router
        .mutate_and_apply(&svc.tasks, "Remove CAKE QoS shaper", |cfg| {
            let before = cfg.qos_rules.len();
            cfg.qos_rules.retain(|r| r.id != id);
            if cfg.qos_rules.len() == before {
                return Err(format!("QoS rule '{id}' not found"));
            }
            Ok(())
        })
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    if let Some(iface) = removed_iface {
        teardown_qos_iface(&iface).await;
    }
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_list_conntrack(
    State(svc): State<ControlService>,
    Query(q): Query<ConntrackQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = list_conntrack_flows(&q.q, q.limit).await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_drop_conntrack(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<DropConntrackBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    drop_conntrack_flow(
        &body.protocol,
        &body.src_ip,
        &body.dst_ip,
        body.src_port,
        body.dst_port,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "dropped": true })))
}

pub(crate) async fn http_capture_pcap(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CapturePcapBody>,
) -> Result<Response, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let bytes = capture_pcap(
        &body.interface,
        &body.filter,
        body.duration_secs,
        body.max_packets,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let safe_iface: String = body
        .interface
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let filename = format!("klyro-{}-{}.pcap", safe_iface, now_unix_ms() / 1000);
    let mut resp = Response::new(Body::from(bytes));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.tcpdump.pcap"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, disp);
    }
    Ok(resp.into_response())
}
