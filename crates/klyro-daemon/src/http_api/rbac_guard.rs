use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use klyro_rbac::ResourceKind;

#[derive(Clone)]
pub(crate) struct RbacAuthorized(pub klyro_auth::AuthenticatedUser);

pub(crate) fn extract_client_ip(headers: &HeaderMap) -> Option<String> {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(first.to_string());
    }
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub(crate) fn subject_from_user(
    user: &klyro_auth::AuthenticatedUser,
    headers: &HeaderMap,
) -> klyro_rbac::Subject {
    let legacy_role = match user.role {
        klyro_auth::Role::Viewer => klyro_rbac::LegacyRole::Viewer,
        klyro_auth::Role::Operator => klyro_rbac::LegacyRole::Operator,
        klyro_auth::Role::Admin => klyro_rbac::LegacyRole::Admin,
    };
    let token_id = (user.auth_method == "api_token").then(|| user.sub.clone());
    klyro_rbac::Subject {
        username: user.username.clone(),
        groups: user.groups.clone(),
        legacy_role,
        token_id,
        source_ip: extract_client_ip(headers),
    }
}

/// Evaluates fine-grained RBAC (`<domain>:<action>`, scope, delegations, time gates, CIDRs).
pub(crate) fn authorize_permission(
    svc: &ControlService,
    headers: &HeaderMap,
    permission: &str,
    resource_kind: ResourceKind,
    resource_id: Option<&str>,
    consume_use: bool,
) -> Result<klyro_auth::AuthenticatedUser, ApiErr> {
    let user = svc
        .auth
        .authenticate_headers(headers)
        .map_err(|e| api_err(e.status_code(), e.to_string()))?;
    let subject = subject_from_user(&user, headers);
    let source_ip = subject.source_ip.clone();
    let dec = svc.rbac.evaluate(&klyro_rbac::AccessCheckRequest {
        subject,
        permission: permission.to_string(),
        resource_kind,
        resource_id: resource_id.map(ToString::to_string),
        project_id: None,
        now_ms: None,
        consume_use,
    });
    if !dec.allowed {
        let target = format!("{}:{}", resource_kind.as_str(), resource_id.unwrap_or("*"));
        let outcome = if dec.time_gate_blocked { "time_gated" } else { "deny" };
        svc.rbac.record_audit(&user.username, permission, &target, outcome, &dec.reason, source_ip.as_deref());
        return Err(api_err(StatusCode::FORBIDDEN, dec.reason));
    }
    Ok(user)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RouteRequirement {
    pub permission: &'static str,
    pub resource_kind: ResourceKind,
    pub resource_id: Option<String>,
    pub consume_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RoutePolicy {
    Public,
    HandlerManaged,
    AuthenticatedOnly,
    Require(RouteRequirement),
}

fn req(permission: &'static str, resource_kind: ResourceKind, resource_id: Option<String>, consume_use: bool) -> RoutePolicy {
    RoutePolicy::Require(RouteRequirement { permission, resource_kind, resource_id, consume_use })
}

pub(crate) fn extract_param(template: &str, actual: &str, name: &str) -> Option<String> {
    let t_segs: Vec<&str> = template.split('/').filter(|s| !s.is_empty()).collect();
    let a_segs: Vec<&str> = actual.split('/').filter(|s| !s.is_empty()).collect();
    let single = format!("{{{name}}}");
    let wildcard = format!("{{*{name}}}");
    for (idx, seg) in t_segs.iter().enumerate() {
        if *seg == wildcard {
            return (idx < a_segs.len()).then(|| a_segs[idx..].join("/"));
        }
        if *seg == single {
            return a_segs.get(idx).map(|s| (*s).to_string());
        }
    }
    None
}

fn is_public_route(method: &Method, template: &str) -> bool {
    const PUBLIC_PATHS: &[&str] = &[
        "/healthz",
        "/_klyro/wake",
        "/_klyro/wake-status",
        "/v1/nas/dl/{token}",
        "/edge/{id}",
        "/webdav/{share_id}",
        "/webdav/{share_id}/{*rel}",
        "/v1/wallboard/snapshot",
        "/v1/wallboard/ws",
        "/v1/wallboard/party-session",
        "/v1/passes/{id}/info",
        "/v1/passes/{id}/redeem",
        "/v1/passes/{id}/games",
        "/v1/passes/{id}/games/{server_id}/wake",
        "/v1/passes/{id}/files",
        "/v1/passes/{id}/files/download",
        "/v1/passes/{id}/files/part",
        "/v1/passes/{id}/files/complete",
        "/v1/passes/{id}/car/heartbeat",
        "/v1/passes/{id}/car/status",
        "/v1/passes/{id}/car/workloads/{wid}/wake",
        "/v1/car/pair/request",
        "/v1/party/{id}/info",
        "/v1/party/{id}/join",
        "/v1/party/{id}/ws",
        "/v1/party/{id}/upload/{upload_id}/ws",
        "/v1/party/{id}/upload/{upload_id}",
        "/v1/party/{id}/upload/{upload_id}/init",
        "/v1/party/{id}/upload/{upload_id}/part",
        "/v1/party/{id}/upload/{upload_id}/complete",
        "/v1/party/{id}/media/{media_id}",
        "/v1/party/{id}/media/{media_id}/sub/{sub_idx}",
    ];
    PUBLIC_PATHS.contains(&template) || (template == "/v1/car/pair/{id}" && *method == Method::GET)
}

fn is_handler_managed(method: &Method, template: &str) -> bool {
    template.starts_with("/v1/rbac")
        || template.starts_with("/v1/databases")
        || template.starts_with("/v1/vault")
        || (template == "/v1/console/sessions" && *method == Method::POST)
        || (template == "/v1/secrets" && *method == Method::POST)
}

fn resolve_workload_policy(method: &Method, template: &str, actual: &str) -> RoutePolicy {
    let id = extract_param(template, actual, "id");
    let is_read = *method == Method::GET || *method == Method::HEAD;
    if template.starts_with("/v1/workloads/{id}/files") {
        return req("workloads:files", ResourceKind::Workload, id, false);
    }
    let (perm, consume) = match template {
        "/v1/workloads" | "/v1/sandboxes" if is_read => return req("workloads:read", ResourceKind::Workload, None, false),
        "/v1/workloads/{id}/inspect"
        | "/v1/workloads/{id}/metrics"
        | "/v1/workloads/{id}/ports"
        | "/v1/workloads/{id}/logs"
        | "/v1/workloads/{id}/logs/stream" => ("workloads:read", false),
        "/v1/workloads/{id}/sleep-policy" | "/v1/workloads/{id}/snapshots" | "/v1/workloads/{id}/checkpoints" if is_read => ("workloads:read", false),
        "/v1/workloads"
        | "/v1/workloads/import-compose"
        | "/v1/workloads/{id}/clone"
        | "/v1/workloads/{id}/save-template"
        | "/v1/workloads/{id}/sandbox"
        | "/v1/sandboxes/{id}/promote" => ("workloads:create", false),
        "/v1/workloads/{id}" | "/v1/sandboxes/{id}" if *method == Method::DELETE => ("workloads:delete", true),
        "/v1/workloads/{id}"
        | "/v1/workloads/{id}/cloud-init"
        | "/v1/workloads/{id}/iso"
        | "/v1/workloads/{id}/disks/resize"
        | "/v1/workloads/{id}/sleep-policy"
        | "/v1/workloads/{id}/pull-recreate"
        | "/v1/workloads/{id}/mounts/quick-share"
        | "/v1/sandboxes/{id}/extend" => ("workloads:update", false),
        "/v1/workloads/{id}/start"
        | "/v1/workloads/{id}/stop"
        | "/v1/workloads/{id}/restart"
        | "/v1/workloads/{id}/pause"
        | "/v1/workloads/{id}/resume"
        | "/v1/workloads/{id}/sleep"
        | "/v1/workloads/{id}/wake" => ("workloads:power", false),
        "/v1/workloads/{id}/migrate" => ("workloads:migrate", true),
        "/v1/workloads/{id}/snapshots" | "/v1/workloads/{id}/checkpoints" | "/v1/workloads/{id}/checkpoints/{ckpt_id}/branch" => ("workloads:snapshots", false),
        "/v1/workloads/{id}/snapshots/{snap_id}"
        | "/v1/workloads/{id}/snapshots/{snap_id}/rollback"
        | "/v1/workloads/{id}/checkpoints/{ckpt_id}"
        | "/v1/workloads/{id}/checkpoints/{ckpt_id}/restore" => ("workloads:snapshots", true),
        "/v1/workloads/{id}/display/info" | "/v1/workloads/{id}/display/ws" => ("workloads:console", false),
        _ if is_read => ("workloads:read", false),
        _ => ("workloads:update", false),
    };
    req(perm, ResourceKind::Workload, id, consume)
}

fn resolve_console_policy(console_sessions: &[(String, String)], template: &str, actual: &str) -> RoutePolicy {
    if template != "/v1/console/sessions"
        && let Some(id) = extract_param(template, actual, "id")
        && let Some((_, target)) = console_sessions.iter().find(|(sid, _)| sid == &id)
    {
        return match target.strip_prefix("workload:") {
            Some(wid) => req("workloads:console", ResourceKind::Workload, Some(wid.to_string()), false),
            None => req("host:manage", ResourceKind::Host, None, false),
        };
    }
    req("workloads:console", ResourceKind::Workload, None, false)
}

pub(crate) fn resolve_route_policy_with_sessions(
    method: &Method,
    template: &str,
    actual: &str,
    console_sessions: &[(String, String)],
) -> RoutePolicy {
    if is_public_route(method, template) {
        return RoutePolicy::Public;
    }
    if is_handler_managed(method, template) {
        return RoutePolicy::HandlerManaged;
    }
    let is_read = *method == Method::GET || *method == Method::HEAD;
    if is_read && matches!(template, "/v1/status" | "/v1/events") {
        return RoutePolicy::AuthenticatedOnly;
    }
    if template == "/v1/secrets" && is_read {
        return req("vault:read", ResourceKind::Secret, None, false);
    }
    if template == "/v1/secrets/{*path}" && *method == Method::DELETE {
        return req("vault:write", ResourceKind::Secret, extract_param(template, actual, "path"), true);
    }
    if template.starts_with("/v1/workloads") || template.starts_with("/v1/sandboxes") {
        return resolve_workload_policy(method, template, actual);
    }
    if template.starts_with("/v1/console/sessions") {
        return resolve_console_policy(console_sessions, template, actual);
    }
    if template.starts_with("/v1/tokens") {
        return req("tokens:manage", ResourceKind::Rbac, extract_param(template, actual, "id"), !is_read);
    }
    if template.starts_with("/v1/system/recovery") {
        return req("recovery:manage", ResourceKind::Host, None, !is_read);
    }
    if (template == "/v1/tasks" || template == "/v1/cluster/nodes") && is_read {
        return req("host:read", ResourceKind::Host, None, false);
    }
    if template.starts_with("/v1/host") {
        let consume = matches!(template, "/v1/host/power" | "/v1/host/disks/format" | "/v1/host/disks/luks/format");
        return req(if is_read { "host:read" } else { "host:manage" }, ResourceKind::Host, None, !is_read && consume);
    }
    if matches!(template, "/v1/cluster/join" | "/v1/cluster/join-token") {
        return req("cluster:manage", ResourceKind::Host, None, true);
    }
    if template == "/v1/manifests/apply" {
        return req("cluster:manage", ResourceKind::Host, None, false);
    }
    if template.starts_with("/v1/updates") {
        return req(if is_read { "host:read" } else { "updates:apply" }, ResourceKind::Host, None, !is_read);
    }
    if template == "/v1/storage" || template.starts_with("/v1/images") || template.starts_with("/v1/nas/") {
        let rid = extract_param(template, actual, "name").or_else(|| extract_param(template, actual, "id"));
        return req(if is_read { "storage:read" } else { "storage:manage" }, ResourceKind::Storage, rid, *method == Method::DELETE);
    }
    if template.starts_with("/v1/routes") {
        let rid = extract_param(template, actual, "hostname");
        return req(if is_read { "networking:read" } else { "networking:manage" }, ResourceKind::Route, rid, *method == Method::DELETE);
    }
    if template == "/v1/networking/microseg/quarantine/{workload_id}" {
        return req("networking:manage", ResourceKind::Workload, extract_param(template, actual, "workload_id"), false);
    }
    if template.starts_with("/v1/firewall")
        || template.starts_with("/v1/router")
        || template.starts_with("/v1/vpn/wireguard")
        || template.starts_with("/v1/networks")
        || template.starts_with("/v1/networking/")
        || template.starts_with("/v1/remote/")
    {
        let read_op = is_read || template == "/v1/router/validate";
        return req(if read_op { "networking:read" } else { "networking:manage" }, ResourceKind::Any, None, false);
    }
    if matches!(template, "/v1/offloads/{id}/credentials" | "/v1/offloads/{id}/credentials/rotate") {
        return req("offload:credentials", ResourceKind::Storage, extract_param(template, actual, "id"), true);
    }
    if template.starts_with("/v1/offloads")
        || template.starts_with("/v1/providers")
        || template.starts_with("/v1/backups")
        || template.starts_with("/v1/cloud-mounts")
    {
        let rid = extract_param(template, actual, "id").or_else(|| extract_param(template, actual, "route_id"));
        let consume = *method == Method::DELETE || template.ends_with("/restore");
        return req(if is_read { "offload:read" } else { "offload:manage" }, ResourceKind::Storage, rid, !is_read && consume);
    }
    if template.starts_with("/v1/telemetry") || template.starts_with("/v1/observatory") || template.starts_with("/v1/alerts") {
        return req(if is_read { "observatory:read" } else { "observatory:manage" }, ResourceKind::Any, None, false);
    }
    if template.starts_with("/v1/games") {
        let rid = extract_param(template, actual, "id");
        let read_op = is_read && template != "/v1/games/{id}/files";
        return req(if read_op { "games:read" } else { "games:manage" }, ResourceKind::Game, rid, *method == Method::DELETE);
    }
    if template.starts_with("/v1/functions") {
        let rid = extract_param(template, actual, "id");
        let read_op = is_read || template == "/v1/functions/{id}/invoke";
        return req(if read_op { "functions:read" } else { "functions:manage" }, ResourceKind::Function, rid, *method == Method::DELETE);
    }
    if template.starts_with("/v1/passes")
        || template.starts_with("/v1/car/pair")
        || template.starts_with("/v1/party")
        || template.starts_with("/v1/wallboard")
    {
        return req("passes:manage", ResourceKind::Any, extract_param(template, actual, "id"), false);
    }
    if is_read {
        req("host:read", ResourceKind::Any, None, false)
    } else {
        req("cluster:manage", ResourceKind::Any, None, true)
    }
}

pub(crate) fn resolve_route_policy(svc: &ControlService, method: &Method, template: &str, actual: &str) -> RoutePolicy {
    let sessions: Vec<(String, String)> = if template.starts_with("/v1/console/sessions/{id}") {
        svc.console.list().into_iter().map(|s| (s.id, s.target)).collect()
    } else {
        Vec::new()
    };
    resolve_route_policy_with_sessions(method, template, actual, &sessions)
}

pub(crate) async fn rbac_middleware(
    State(svc): State<ControlService>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(matched) = req.extensions().get::<MatchedPath>() else {
        return next.run(req).await;
    };
    match resolve_route_policy(&svc, req.method(), matched.as_str(), req.uri().path()) {
        RoutePolicy::Public | RoutePolicy::HandlerManaged => next.run(req).await,
        RoutePolicy::AuthenticatedOnly => match svc.auth.authenticate_headers(req.headers()) {
            Ok(user) => {
                req.extensions_mut().insert(RbacAuthorized(user));
                next.run(req).await
            }
            Err(e) => api_err(e.status_code(), e.to_string()).into_response(),
        },
        RoutePolicy::Require(r) => match authorize_permission(
            &svc,
            req.headers(),
            r.permission,
            r.resource_kind,
            r.resource_id.as_deref(),
            r.consume_use,
        ) {
            Ok(user) => {
                req.extensions_mut().insert(RbacAuthorized(user));
                next.run(req).await
            }
            Err(e) => e.into_response(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_param_supports_single_and_wildcard_segments() {
        assert_eq!(extract_param("/v1/workloads/{id}/start", "/v1/workloads/app-1/start", "id"), Some("app-1".into()));
        assert_eq!(extract_param("/v1/secrets/{*path}", "/v1/secrets/prod/db/pass", "path"), Some("prod/db/pass".into()));
        assert_eq!(extract_param("/v1/routes/{hostname}", "/v1/routes/app.example.com", "hostname"), Some("app.example.com".into()));
        assert_eq!(extract_param("/v1/workloads", "/v1/workloads", "id"), None);
    }

    #[test]
    fn route_policy_maps_domains_and_public_routes() {
        let p = |m: Method, t: &str, a: &str| resolve_route_policy_with_sessions(&m, t, a, &[]);
        assert_eq!(p(Method::GET, "/healthz", "/healthz"), RoutePolicy::Public);
        assert_eq!(p(Method::GET, "/v1/status", "/v1/status"), RoutePolicy::AuthenticatedOnly);
        assert_eq!(p(Method::GET, "/v1/events", "/v1/events"), RoutePolicy::AuthenticatedOnly);
        assert_eq!(p(Method::POST, "/v1/secrets", "/v1/secrets"), RoutePolicy::HandlerManaged);
        assert_eq!(p(Method::POST, "/v1/console/sessions", "/v1/console/sessions"), RoutePolicy::HandlerManaged);
        assert_eq!(p(Method::GET, "/v1/databases", "/v1/databases"), RoutePolicy::HandlerManaged);
        assert_eq!(p(Method::GET, "/v1/car/pair/{id}", "/v1/car/pair/p1"), RoutePolicy::Public);
        assert_eq!(p(Method::POST, "/v1/car/pair/{id}/approve", "/v1/car/pair/p1/approve"), req("passes:manage", ResourceKind::Any, Some("p1".into()), false));
        assert_eq!(p(Method::DELETE, "/v1/secrets/{*path}", "/v1/secrets/prod/api-key"), req("vault:write", ResourceKind::Secret, Some("prod/api-key".into()), true));
        assert_eq!(p(Method::POST, "/v1/workloads/{id}/start", "/v1/workloads/app-1/start"), req("workloads:power", ResourceKind::Workload, Some("app-1".into()), false));
        assert_eq!(p(Method::DELETE, "/v1/routes/{hostname}", "/v1/routes/api.local"), req("networking:manage", ResourceKind::Route, Some("api.local".into()), true));
        assert_eq!(p(Method::GET, "/v1/offloads/{id}/credentials", "/v1/offloads/o1/credentials"), req("offload:credentials", ResourceKind::Storage, Some("o1".into()), true));
        assert_eq!(p(Method::POST, "/v1/host/power", "/v1/host/power"), req("host:manage", ResourceKind::Host, None, true));
        assert_eq!(p(Method::GET, "/v1/tokens", "/v1/tokens"), req("tokens:manage", ResourceKind::Rbac, None, false));

        let sessions = vec![("s-wk".into(), "workload:app-1".into()), ("s-host".into(), "host".into())];
        assert_eq!(
            resolve_route_policy_with_sessions(&Method::POST, "/v1/console/sessions/{id}/input", "/v1/console/sessions/s-wk/input", &sessions),
            req("workloads:console", ResourceKind::Workload, Some("app-1".into()), false)
        );
        assert_eq!(
            resolve_route_policy_with_sessions(&Method::POST, "/v1/console/sessions/{id}/input", "/v1/console/sessions/s-host/input", &sessions),
            req("host:manage", ResourceKind::Host, None, false)
        );
    }
}
