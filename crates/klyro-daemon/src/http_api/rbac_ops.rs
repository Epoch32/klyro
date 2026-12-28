use super::rbac::rbac_err;
use super::{ApiErr, authorize_permission, subject_from_user};
use crate::service::ControlService;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_host_ops::now_unix_ms;
use klyro_rbac::{
    AccessCheckRequest, AccessRequest, CreateDelegationInput, DelegationGrant, Principal,
    ResourceKind, Scope, TimeGate,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CreateDelegationBody {
    grantee: Principal,
    permissions: Vec<String>,
    #[serde(default)]
    scope: Scope,
    #[serde(default)]
    ttl_minutes: Option<u64>,
    #[serde(default)]
    expires_at_ms: Option<u64>,
    #[serde(default)]
    time_gate: Option<TimeGate>,
    #[serde(default)]
    allowed_cidrs: Vec<String>,
    #[serde(default)]
    max_uses: Option<u32>,
    #[serde(default)]
    max_depth: Option<u8>,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
pub(crate) struct CreateRequestBody {
    permissions: Vec<String>,
    #[serde(default)]
    scope: Scope,
    #[serde(default = "default_ttl_mins")]
    ttl_minutes: u64,
    #[serde(default)]
    reason: String,
}

fn default_ttl_mins() -> u64 {
    60
}

#[derive(Deserialize, Default)]
pub(crate) struct DecisionNoteBody {
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
pub(crate) struct AuditQuery {
    #[serde(default = "default_audit_limit")]
    limit: usize,
}

fn default_audit_limit() -> usize {
    100
}

pub(crate) async fn http_list_delegations(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:read", ResourceKind::Rbac, None, false)?;
    Ok(Json(serde_json::json!({ "delegations": svc.rbac.snapshot().delegations })))
}

pub(crate) async fn http_create_delegation(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateDelegationBody>,
) -> Result<(StatusCode, Json<DelegationGrant>), ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:delegate",
        ResourceKind::Rbac,
        None,
        false,
    )?;
    let now = now_unix_ms();
    let expires_at_ms = body
        .expires_at_ms
        .or_else(|| body.ttl_minutes.map(|m| now.saturating_add(m.saturating_mul(60_000))))
        .unwrap_or_else(|| now.saturating_add(3_600_000));
    let grantor = subject_from_user(&user, &headers);
    let grant = svc
        .rbac
        .create_delegation(CreateDelegationInput {
            grantor,
            grantee: body.grantee,
            permissions: body.permissions,
            scope: body.scope,
            expires_at_ms,
            time_gate: body.time_gate,
            allowed_cidrs: body.allowed_cidrs,
            max_uses: body.max_uses,
            max_depth: body.max_depth,
            reason: body.reason,
            now_ms: Some(now),
        })
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:delegate",
        &format!("{} -> {}", grant.id, grant.grantee.display()),
        "allow",
        &grant.reason,
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok((StatusCode::CREATED, Json(grant)))
}

pub(crate) async fn http_revoke_delegation(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = svc.auth.authorize(&headers, klyro_auth::Role::Viewer)?;
    let is_owner = svc
        .rbac
        .snapshot()
        .delegations
        .iter()
        .any(|d| d.id == id && d.grantor.eq_ignore_ascii_case(&user.username));
    if !is_owner {
        authorize_permission(
            &svc,
            &headers,
            "rbac:delegate",
            ResourceKind::Rbac,
            Some(&id),
            false,
        )?;
    }
    let count = svc.rbac.revoke_delegation(&id, &user.username).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:delegation.revoke",
        &format!("delegation:{id}"),
        "allow",
        &format!("revoked {count} grant(s) including descendants"),
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(serde_json::json!({ "revoked": count, "id": id })))
}

pub(crate) async fn http_list_requests(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = svc.auth.authorize(&headers, klyro_auth::Role::Viewer)?;
    let can_read_all = svc
        .rbac
        .evaluate(&AccessCheckRequest {
            subject: subject_from_user(&user, &headers),
            permission: "rbac:read".into(),
            resource_kind: ResourceKind::Rbac,
            resource_id: None,
            project_id: None,
            now_ms: None,
            consume_use: false,
        })
        .allowed;
    let requests: Vec<_> = svc
        .rbac
        .snapshot()
        .requests
        .into_iter()
        .filter(|r| can_read_all || r.requester.eq_ignore_ascii_case(&user.username))
        .collect();
    Ok(Json(serde_json::json!({ "requests": requests })))
}

pub(crate) async fn http_create_request(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateRequestBody>,
) -> Result<(StatusCode, Json<AccessRequest>), ApiErr> {
    let user = svc.auth.authorize(&headers, klyro_auth::Role::Viewer)?;
    let req = svc
        .rbac
        .create_request(AccessRequest {
            id: String::new(),
            requester: user.username.clone(),
            permissions: body.permissions,
            scope: body.scope,
            ttl_minutes: body.ttl_minutes,
            reason: body.reason,
            status: Default::default(),
            decided_by: None,
            decided_at_ms: None,
            decision_note: String::new(),
            grant_id: None,
            created_at_ms: 0,
        })
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:request.create",
        &req.id,
        "pending",
        &req.reason,
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok((StatusCode::CREATED, Json(req)))
}

pub(crate) async fn http_approve_request(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<DecisionNoteBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:delegate",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    let approver = subject_from_user(&user, &headers);
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let (req, grant) = svc
        .rbac
        .approve_request(&id, &approver, note)
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:request.approve",
        &format!("{id} -> {}", grant.id),
        "allow",
        &req.decision_note,
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(serde_json::json!({ "request": req, "grant": grant })))
}

pub(crate) async fn http_deny_request(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<DecisionNoteBody>>,
) -> Result<Json<AccessRequest>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:delegate",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let req = svc
        .rbac
        .deny_request(&id, &user.username, note)
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:request.deny",
        &id,
        "deny",
        &req.decision_note,
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(req))
}

pub(crate) async fn http_simulate(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<AccessCheckRequest>,
) -> Result<Json<klyro_rbac::Decision>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:read", ResourceKind::Rbac, None, false)?;
    Ok(Json(svc.rbac.evaluate(&body)))
}

pub(crate) async fn http_list_audit(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<AuditQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:audit", ResourceKind::Rbac, None, false)?;
    Ok(Json(serde_json::json!({ "entries": svc.rbac.list_audit(q.limit) })))
}
