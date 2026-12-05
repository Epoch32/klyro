use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::{FirewallRule, PortForwardRule};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use nexus_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpdateFirewallConfigBody {
    enabled: bool,
    default_input_policy: String,
}

#[derive(Deserialize)]
pub(crate) struct AddFirewallRuleBody {
    #[serde(default = "default_direction")]
    direction: String,
    #[serde(default = "default_action")]
    action: String,
    #[serde(default = "default_protocol")]
    protocol: String,
    #[serde(default)]
    port: String,
    #[serde(default)]
    source_cidr: String,
    #[serde(default)]
    comment: String,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Deserialize)]
pub(crate) struct AddPortForwardBody {
    #[serde(default = "default_protocol")]
    protocol: String,
    external_port: u16,
    target_ip: String,
    target_port: u16,
    #[serde(default)]
    workload_id: Option<String>,
    #[serde(default)]
    comment: String,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_direction() -> String {
    "input".into()
}
fn default_action() -> String {
    "accept".into()
}
fn default_protocol() -> String {
    "tcp".into()
}
fn default_true() -> bool {
    true
}

pub(crate) async fn http_get_firewall(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = svc.firewall.snapshot();
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_update_firewall_config(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateFirewallConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .firewall
        .update_settings(&svc.tasks, body.enabled, &body.default_input_policy)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_add_firewall_rule(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<AddFirewallRuleBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let rule = FirewallRule {
        id: String::new(),
        direction: body.direction,
        action: body.action,
        protocol: body.protocol,
        port: body.port,
        source_cidr: body.source_cidr,
        comment: body.comment,
        enabled: body.enabled,
        created_at_ms: 0,
    };
    let snap = svc
        .firewall
        .add_rule(&svc.tasks, rule)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_firewall_rule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .firewall
        .delete_rule(&svc.tasks, &id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_add_port_forward(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<AddPortForwardBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let pf = PortForwardRule {
        id: String::new(),
        protocol: body.protocol,
        external_port: body.external_port,
        target_ip: body.target_ip,
        target_port: body.target_port,
        workload_id: body.workload_id.filter(|s| !s.trim().is_empty()),
        comment: body.comment,
        enabled: body.enabled,
        created_at_ms: 0,
    };
    let snap = svc
        .firewall
        .add_port_forward(&svc.tasks, pf)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_delete_port_forward(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .firewall
        .delete_port_forward(&svc.tasks, &id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_apply_firewall(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let snap = svc
        .firewall
        .apply_now()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}
