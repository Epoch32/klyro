use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::{CLOUDFLARE_VAULT_PATH, CaddyRoutesStatus, Dns01TlsConfig, PublishedRoute};
use axum::extract::{Path, State};
use axum::http::{StatusCode};
use axum::Json;
use klyro_raft::StateCommand;
use serde::Deserialize;

fn routes_status_for(svc: &ControlService) -> CaddyRoutesStatus {
    let has_token = svc.raft.state().secrets.contains_key(CLOUDFLARE_VAULT_PATH);
    svc.routes.status_with_vault(has_token)
}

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
    #[serde(default = "klyro_core::default_true")]
    enabled: bool,
    #[serde(default)]
    wake_on_http: bool,
    #[serde(default)]
    idle_sleep_mins: Option<u32>,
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
    #[serde(default)]
    wake_on_http: Option<bool>,
    #[serde(default)]
    idle_sleep_mins: Option<Option<u32>>,
}

fn default_scheme() -> String {
    "http".into()
}


pub(crate) async fn http_list_routes(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let routes = svc.routes.list();
    let status = routes_status_for(&svc);
    Ok(Json(serde_json::json!({
        "routes": routes,
        "status": status,
    })))
}

pub(crate) async fn http_upsert_route(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<UpsertRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {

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
            wake_on_http: body.wake_on_http,
            idle_sleep_mins: body.idle_sleep_mins.filter(|&m| m > 0),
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
        "status": routes_status_for(&svc),
    })))
}

pub(crate) async fn http_update_route(
    State(svc): State<ControlService>,
    Path(hostname): Path<String>,
    _auth: super::RequireAdmin,
    Json(body): Json<PatchRouteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    if let Some(wake) = body.wake_on_http {
        route.wake_on_http = wake;
    }
    if let Some(idle) = body.idle_sleep_mins {
        route.idle_sleep_mins = idle.filter(|&m| m > 0);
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
        "status": routes_status_for(&svc),
    })))
}

pub(crate) async fn http_delete_route(
    State(svc): State<ControlService>,
    Path(hostname): Path<String>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
        "status": routes_status_for(&svc),
    })))
}

#[derive(Deserialize)]
pub(crate) struct UpdateRoutesConfigBody {
    #[serde(default)]
    default_base_domain: Option<String>,
}

pub(crate) async fn http_update_routes_config(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<UpdateRoutesConfigBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
        "status": routes_status_for(&svc),
    })))
}

#[derive(Deserialize)]
pub(crate) struct UpdateRoutesTlsBody {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub wildcard_domain: Option<String>,
    #[serde(default)]
    pub api_token: Option<String>,
}

pub(crate) async fn http_update_routes_tls(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<UpdateRoutesTlsBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let trimmed_token = body
        .api_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut effective_token: Option<String> = trimmed_token.map(ToString::to_string);
    if body.enabled {
        if let Some(tok) = trimmed_token {
            let sealed = svc
                .vault
                .seal(CLOUDFLARE_VAULT_PATH, tok.as_bytes())
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            svc.raft
                .commit(StateCommand::PutSecret {
                    path: CLOUDFLARE_VAULT_PATH.to_string(),
                    sealed,
                })
                .await
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        } else if let Some(sealed) = svc.raft.state().secrets.get(CLOUDFLARE_VAULT_PATH) {
            if let Ok(raw) = svc.vault.unseal(CLOUDFLARE_VAULT_PATH, sealed)
                && let Ok(s) = String::from_utf8(raw)
            {
                effective_token = Some(s);
            }
        } else {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "Cloudflare API token is required when enabling DNS-01 TLS for the first time",
            ));
        }
    }

    let wildcard = body
        .wildcard_domain
        .as_deref()
        .map(|d| d.trim().trim_start_matches("*.").to_ascii_lowercase())
        .filter(|d| !d.is_empty());

    let cfg = if body.enabled {
        Dns01TlsConfig {
            provider: Some("cloudflare".into()),
            wildcard_domain: wildcard.clone(),
            vault_path: Some(CLOUDFLARE_VAULT_PATH.into()),
        }
    } else {
        Dns01TlsConfig::default()
    };

    svc.routes
        .set_dns01_config(cfg, effective_token.as_deref())
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let msg = if body.enabled {
        match wildcard {
            Some(dom) => format!("Enabled Cloudflare DNS-01 wildcard TLS for *.{dom}"),
            None => "Enabled Cloudflare DNS-01 TLS for published routes".into(),
        }
    } else {
        "Disabled Cloudflare DNS-01 TLS (using standard HTTP-01)".into()
    };
    svc.tasks.record_instant("route.tls", "Update Caddy DNS-01 TLS", "cloudflare", true, &msg);
    svc.tasks.notify_state_changed("networking");

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": msg,
        "status": routes_status_for(&svc),
    })))
}

pub(crate) async fn http_reload_routes(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.routes
        .apply_to_caddy()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.notify_state_changed("networking");
    Ok(Json(serde_json::json!({
        "ok": true,
        "status": routes_status_for(&svc),
    })))
}
