use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::PublishedRoute;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct UpsertRouteBody {
    hostname: String,
    #[serde(default)]
    workload_id: Option<String>,
    #[serde(default)]
    upstream_host: String,
    upstream_port: u16,
    #[serde(default = "default_scheme")]
    upstream_scheme: String,
    #[serde(default)]
    tls_insecure_skip_verify: bool,
    #[serde(default)]
    protect_sso: bool,
    #[serde(default)]
    tls_internal: bool,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Deserialize)]
pub(crate) struct PatchRouteBody {
    #[serde(default)]
    workload_id: Option<Option<String>>,
    #[serde(default)]
    upstream_host: Option<String>,
    #[serde(default)]
    upstream_port: Option<u16>,
    #[serde(default)]
    upstream_scheme: Option<String>,
    #[serde(default)]
    tls_insecure_skip_verify: Option<bool>,
    #[serde(default)]
    protect_sso: Option<bool>,
    #[serde(default)]
    tls_internal: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
}

fn default_scheme() -> String {
    "http".into()
}

fn default_true() -> bool {
    true
}

pub(crate) async fn http_list_routes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let routes = svc.routes.list();
    let status = svc.routes.status();
    Ok(Json(serde_json::json!({
        "routes": routes,
        "status": status,
    })))
}

pub(crate) async fn http_upsert_route(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpsertRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;

    // If a workload_id is provided and upstream_host is blank, resolve its SDN IP automatically.
    let mut upstream_host = body.upstream_host.trim().to_string();
    if upstream_host.is_empty()
        && let Some(ref wid) = body.workload_id
        && let Some(wk) = svc.raft.state().workloads.get(wid)
        && let Ok(plan) = svc.workloads.plan(wid, wk)
    {
        upstream_host = plan.ip.to_string();
    }

    let saved = svc
        .routes
        .upsert(PublishedRoute {
            hostname: body.hostname,
            workload_id: body.workload_id,
            upstream_host,
            upstream_port: body.upstream_port,
            upstream_scheme: body.upstream_scheme,
            tls_insecure_skip_verify: body.tls_insecure_skip_verify,
            protect_sso: body.protect_sso,
            tls_internal: body.tls_internal,
            enabled: body.enabled,
            created_at_ms: 0,
        })
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    svc.tasks.record_instant(
        "route.publish",
        format!("Publish https://{}", saved.hostname),
        &saved.hostname,
        true,
        format!(
            "→ {}://{}:{} ({})",
            saved.upstream_scheme,
            saved.upstream_host,
            saved.upstream_port,
            if saved.protect_sso { "Authelia SSO" } else { "Public" }
        ),
    );
    svc.tasks.notify_state_changed("networking");

    Ok(Json(serde_json::json!({
        "route": saved,
        "status": svc.routes.status(),
    })))
}

pub(crate) async fn http_update_route(
    State(svc): State<ControlService>,
    Path(hostname): Path<String>,
    headers: HeaderMap,
    Json(body): Json<PatchRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let mut route = svc
        .routes
        .get(&hostname)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("route '{hostname}' not found")))?;

    if let Some(wid) = body.workload_id {
        route.workload_id = wid;
    }
    if let Some(host) = body.upstream_host {
        route.upstream_host = host;
    }
    if let Some(port) = body.upstream_port {
        route.upstream_port = port;
    }
    if let Some(scheme) = body.upstream_scheme {
        route.upstream_scheme = scheme;
    }
    if let Some(skip) = body.tls_insecure_skip_verify {
        route.tls_insecure_skip_verify = skip;
    }
    if let Some(sso) = body.protect_sso {
        route.protect_sso = sso;
    }
    if let Some(internal) = body.tls_internal {
        route.tls_internal = internal;
    }
    if let Some(enabled) = body.enabled {
        route.enabled = enabled;
    }

    let saved = svc
        .routes
        .upsert(route)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    svc.tasks.record_instant(
        "route.update",
        format!("Update route https://{}", saved.hostname),
        &saved.hostname,
        true,
        format!(
            "{} · {}",
            if saved.enabled { "Active" } else { "Paused" },
            if saved.protect_sso { "Authelia SSO" } else { "Public" }
        ),
    );
    svc.tasks.notify_state_changed("networking");

    Ok(Json(serde_json::json!({
        "route": saved,
        "status": svc.routes.status(),
    })))
}

pub(crate) async fn http_delete_route(
    State(svc): State<ControlService>,
    Path(hostname): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let removed = svc
        .routes
        .remove(&hostname)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !removed {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("route '{hostname}' not found"),
        ));
    }
    svc.tasks.record_instant(
        "route.delete",
        format!("Unpublish https://{hostname}"),
        &hostname,
        true,
        "Removed route and reloaded Caddy",
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "deleted": hostname,
        "status": svc.routes.status(),
    })))
}

#[derive(Deserialize)]
pub(crate) struct UpdateRoutesConfigBody {
    #[serde(default)]
    default_base_domain: Option<String>,
}

pub(crate) async fn http_update_routes_config(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<UpdateRoutesConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let saved = svc
        .routes
        .set_default_base_domain(body.default_base_domain)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "route.config",
        "Update default workload base domain",
        saved.as_deref().unwrap_or("auto"),
        true,
        match &saved {
            Some(d) => format!("Default workload base domain set to *.{d}"),
            None => "Cleared custom base domain (using Klyro domain)".into(),
        },
    );
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "default_base_domain": saved,
        "status": svc.routes.status(),
    })))
}

pub(crate) async fn http_reload_routes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.routes
        .apply_to_caddy()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "ok": true,
        "status": svc.routes.status(),
    })))
}
