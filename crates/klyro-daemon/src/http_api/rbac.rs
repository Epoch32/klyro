use super::rbac_ops::{
    http_approve_request, http_create_delegation, http_create_request, http_deny_request,
    http_list_audit, http_list_delegations, http_list_requests, http_revoke_delegation,
    http_simulate,
};
use super::{ApiErr, api_err, authorize_permission, subject_from_user};
use crate::service::ControlService;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use klyro_host_ops::now_unix_ms;
use klyro_rbac::{
    ProjectRecord, RbacError, ResourceKind, RoleBinding, RoleDefinition, TimeGate,
    builtin_permissions,
};
use serde::Deserialize;

pub(crate) fn rbac_err(err: RbacError) -> ApiErr {
    let status = match err {
        RbacError::NotFound(_) => StatusCode::NOT_FOUND,
        RbacError::Conflict(_) => StatusCode::CONFLICT,
        RbacError::Invalid(_) => StatusCode::BAD_REQUEST,
        RbacError::Forbidden(_) => StatusCode::FORBIDDEN,
        RbacError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    api_err(status, err.to_string())
}

#[derive(Deserialize)]
struct AssignResourceBody {
    kind: ResourceKind,
    resource_id: String,
}

#[derive(Deserialize)]
struct UpdateBindingBody {
    enabled: Option<bool>,
    time_gate: Option<Option<TimeGate>>,
}

async fn http_rbac_me(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = svc.auth.authorize(&headers, klyro_auth::Role::Viewer)?;
    let subj = subject_from_user(&user, &headers);
    let now = now_unix_ms();
    let effective = svc.rbac.effective_permissions(&subj, None, now);
    let snap = svc.rbac.snapshot();
    let projects: Vec<_> = snap.projects.values().cloned().collect();
    let active_delegations: Vec<_> = snap
        .delegations
        .into_iter()
        .filter(|d| !d.revoked && d.expires_at_ms > now && d.grantee.matches_subject(&subj))
        .collect();
    Ok(Json(serde_json::json!({
        "user": user,
        "effective_permissions": effective,
        "projects": projects,
        "active_delegations": active_delegations,
    })))
}

async fn http_rbac_permissions() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "permissions": builtin_permissions() }))
}

async fn http_rbac_overview(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:read", ResourceKind::Rbac, None, false)?;
    let snap = svc.rbac.snapshot();
    let projects: Vec<_> = snap.projects.into_values().collect();
    let roles: Vec<_> = snap.roles.into_values().collect();
    Ok(Json(serde_json::json!({
        "permissions": builtin_permissions(),
        "projects": projects,
        "roles": roles,
        "bindings": snap.bindings,
        "delegations": snap.delegations,
        "requests": snap.requests,
    })))
}

async fn http_list_projects(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "projects:read", ResourceKind::Project, None, false)?;
    let projects: Vec<_> = svc.rbac.snapshot().projects.into_values().collect();
    Ok(Json(serde_json::json!({ "projects": projects })))
}

async fn http_upsert_project(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ProjectRecord>,
) -> Result<Json<ProjectRecord>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "projects:manage",
        ResourceKind::Project,
        Some(&body.id),
        false,
    )?;
    let saved = svc.rbac.upsert_project(body).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "projects:upsert",
        &format!("project:{}", saved.id),
        "allow",
        "project saved",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(saved))
}

async fn http_update_project(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut body): Json<ProjectRecord>,
) -> Result<Json<ProjectRecord>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "projects:manage",
        ResourceKind::Project,
        Some(&id),
        false,
    )?;
    body.id = id;
    let saved = svc.rbac.upsert_project(body).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "projects:update",
        &format!("project:{}", saved.id),
        "allow",
        "project updated",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(saved))
}

async fn http_delete_project(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "projects:manage",
        ResourceKind::Project,
        Some(&id),
        false,
    )?;
    svc.rbac.delete_project(&id).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "projects:delete",
        &format!("project:{id}"),
        "allow",
        "project deleted",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn http_assign_resource(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<AssignResourceBody>,
) -> Result<Json<ProjectRecord>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "projects:manage",
        ResourceKind::Project,
        Some(&id),
        false,
    )?;
    let saved = svc
        .rbac
        .assign_resource(&id, body.kind, &body.resource_id)
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "projects:assign",
        &format!("project:{id} <- {}:{}", body.kind.as_str(), body.resource_id),
        "allow",
        "resource assigned",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(saved))
}

async fn http_list_roles(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:read", ResourceKind::Rbac, None, false)?;
    let roles: Vec<_> = svc.rbac.snapshot().roles.into_values().collect();
    Ok(Json(serde_json::json!({ "roles": roles })))
}

async fn http_create_role(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<RoleDefinition>,
) -> Result<(StatusCode, Json<RoleDefinition>), ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        Some(&body.id),
        false,
    )?;
    let saved = svc.rbac.upsert_role(body).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:role.upsert",
        &format!("role:{}", saved.id),
        "allow",
        "custom role saved",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn http_update_role(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut body): Json<RoleDefinition>,
) -> Result<Json<RoleDefinition>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    body.id = id;
    let saved = svc.rbac.upsert_role(body).map_err(rbac_err)?;
    svc.tasks.notify_state_changed("rbac");
    svc.rbac.record_audit(
        &user.username,
        "rbac:role.update",
        &format!("role:{}", saved.id),
        "allow",
        "custom role updated",
        None,
    );
    Ok(Json(saved))
}

async fn http_delete_role(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    svc.rbac.delete_role(&id).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:role.delete",
        &format!("role:{id}"),
        "allow",
        "custom role deleted",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn http_list_bindings(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_permission(&svc, &headers, "rbac:read", ResourceKind::Rbac, None, false)?;
    Ok(Json(serde_json::json!({ "bindings": svc.rbac.snapshot().bindings })))
}

async fn http_create_binding(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(mut body): Json<RoleBinding>,
) -> Result<(StatusCode, Json<RoleBinding>), ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        None,
        false,
    )?;
    body.created_by = user.username.clone();
    let saved = svc.rbac.create_binding(body).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:binding.create",
        &format!("{} -> {}", saved.principal.display(), saved.role_id),
        "allow",
        &saved.reason,
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn http_update_binding(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<UpdateBindingBody>,
) -> Result<Json<RoleBinding>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    let saved = svc
        .rbac
        .update_binding(&id, body.enabled, body.time_gate)
        .map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:binding.update",
        &format!("binding:{id}"),
        "allow",
        "binding updated",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(saved))
}

async fn http_delete_binding(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let user = authorize_permission(
        &svc,
        &headers,
        "rbac:manage",
        ResourceKind::Rbac,
        Some(&id),
        false,
    )?;
    svc.rbac.delete_binding(&id).map_err(rbac_err)?;
    svc.rbac.record_audit(
        &user.username,
        "rbac:binding.delete",
        &format!("binding:{id}"),
        "allow",
        "binding deleted",
        None,
    );
    svc.tasks.notify_state_changed("rbac");
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) fn rbac_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/rbac/me", get(http_rbac_me))
        .route("/v1/rbac/permissions", get(http_rbac_permissions))
        .route("/v1/rbac/overview", get(http_rbac_overview))
        .route("/v1/rbac/projects", get(http_list_projects).post(http_upsert_project))
        .route(
            "/v1/rbac/projects/{id}",
            put(http_update_project).delete(http_delete_project),
        )
        .route("/v1/rbac/projects/{id}/assign", post(http_assign_resource))
        .route("/v1/rbac/roles", get(http_list_roles).post(http_create_role))
        .route(
            "/v1/rbac/roles/{id}",
            put(http_update_role).delete(http_delete_role),
        )
        .route("/v1/rbac/bindings", get(http_list_bindings).post(http_create_binding))
        .route(
            "/v1/rbac/bindings/{id}",
            put(http_update_binding).delete(http_delete_binding),
        )
        .route(
            "/v1/rbac/delegations",
            get(http_list_delegations).post(http_create_delegation),
        )
        .route("/v1/rbac/delegations/{id}/revoke", post(http_revoke_delegation))
        .route("/v1/rbac/requests", get(http_list_requests).post(http_create_request))
        .route("/v1/rbac/requests/{id}/approve", post(http_approve_request))
        .route("/v1/rbac/requests/{id}/deny", post(http_deny_request))
        .route("/v1/rbac/simulate", post(http_simulate))
        .route("/v1/rbac/audit", get(http_list_audit))
}
