use crate::service::ControlService;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use nexus_auth::{AuthErrorBody, Role, auth_router};
use nexus_updater::{ApplyOptions, QuorumContext};
use serde::{Deserialize, Serialize};

type ApiErr = (StatusCode, Json<AuthErrorBody>);

fn api_err(status: StatusCode, msg: impl Into<String>) -> ApiErr {
    (status, Json(AuthErrorBody { error: msg.into() }))
}

#[derive(Serialize)]
struct HttpStatus {
    node_id: u64,
    raft_role: String,
    raft_term: u64,
    last_applied_index: u64,
    providers: usize,
    offloads: usize,
    workloads: usize,
    secrets: usize,
    caller: String,
    role: String,
}

#[derive(Serialize)]
struct HttpWorkload {
    id: String,
    kind: String,
    state: String,
    pid: u32,
    ip: String,
    dns_name: String,
    vcpus: u32,
    memory_bytes: u64,
    command_line: String,
    log_path: String,
    message: String,
}

#[derive(Serialize)]
struct HttpInspectWorkload {
    workload: HttpWorkload,
    config_preview: String,
}

#[derive(Deserialize, Default)]
struct StartBody {
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize, Default)]
struct StopBody {
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize, Default)]
struct LogsQuery {
    #[serde(default = "default_tail")]
    tail: usize,
}

fn default_tail() -> usize {
    100
}

#[derive(Deserialize, Default)]
struct ApplyUpdateBody {
    #[serde(default)]
    nexus_only: bool,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    skip_snapshot: bool,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
struct CreateTokenBody {
    label: String,
    role: String,
}

async fn http_health() -> &'static str {
    "ok\n"
}

async fn http_status(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<HttpStatus>, ApiErr> {
    let user = svc.auth.authorize(&headers, Role::Viewer)?;
    let rs = svc.raft.status();
    let st = svc.raft.state();
    Ok(Json(HttpStatus {
        node_id: rs.node_id,
        raft_role: rs.role,
        raft_term: rs.current_term,
        last_applied_index: rs.last_applied_index,
        providers: st.providers.len(),
        offloads: st.offloads.len(),
        workloads: st.workloads.len(),
        secrets: st.secrets.len(),
        caller: user.username,
        role: user.role.as_str().into(),
    }))
}

async fn http_cluster_nodes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (leader, members) = svc.raft.members();
    let nodes: Vec<_> = members
        .into_iter()
        .map(|m| {
            serde_json::json!({
                "node_id": m.node_id,
                "addr": m.addr,
                "is_voter": m.is_voter,
                "is_leader": m.is_leader,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "leader_id": leader.unwrap_or(0),
        "nodes": nodes,
    })))
}

async fn http_list_workloads(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<Vec<HttpWorkload>>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let st = svc.raft.state();
    let list = svc
        .workloads
        .list(&st.workloads)
        .into_iter()
        .map(to_http_workload)
        .collect();
    Ok(Json(list))
}

async fn http_inspect_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<HttpInspectWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let summary = svc
        .workloads
        .summary(&id, &wk)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let config_preview = summary.config_preview.clone();
    Ok(Json(HttpInspectWorkload {
        workload: to_http_workload(summary),
        config_preview,
    }))
}

async fn http_workload_logs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let logs = svc
        .workloads
        .tail_logs(&id, q.tail)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "id": id, "logs": logs })))
}

async fn http_start_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<StartBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let dry_run = body.map(|b| b.dry_run).unwrap_or(false);
    let summary = svc
        .workloads
        .start(&id, &wk, &svc.dns_zone, dry_run)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(to_http_workload(summary)))
}

async fn http_stop_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<StopBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let force = body.map(|b| b.force).unwrap_or(false);
    let summary = svc
        .workloads
        .stop(&id, &wk, force)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(to_http_workload(summary)))
}

async fn http_restart_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<HttpWorkload>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let wk = svc
        .raft
        .state()
        .workloads
        .get(&id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;
    let _ = svc.workloads.stop(&id, &wk, false).await;
    let summary = svc
        .workloads
        .start(&id, &wk, &svc.dns_zone, false)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(to_http_workload(summary)))
}

async fn http_check_updates(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let res = svc
        .updater
        .check_updates()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_apply_updates(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    body: Option<Json<ApplyUpdateBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let opts = body.map(|b| b.0).unwrap_or_default();
    let (leader_id, members) = svc.raft.members();
    let total_voters = members.iter().filter(|m| m.is_voter).count().max(1);
    let is_leader = leader_id == Some(svc.raft.status().node_id);
    let res = svc
        .updater
        .apply_updates(
            ApplyOptions {
                nexus_only: opts.nexus_only,
                dry_run: opts.dry_run,
                skip_snapshot: opts.skip_snapshot,
                force: opts.force,
            },
            QuorumContext {
                total_voters,
                is_leader,
            },
        )
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_list_snapshots(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snaps = svc
        .updater
        .list_snapshots()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::json!({ "snapshots": snaps })))
}

async fn http_list_tokens(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    Ok(Json(serde_json::json!({ "tokens": svc.auth.tokens.list() })))
}

async fn http_create_token(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateTokenBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let role: Role = body
        .role
        .parse()
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let (token, record) = svc.auth.tokens.create(body.label, role);
    Ok(Json(serde_json::json!({
        "token": token,
        "record": record,
    })))
}

async fn http_delete_token(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let revoked = svc.auth.tokens.revoke(&id);
    Ok(Json(serde_json::json!({ "revoked": revoked })))
}

fn to_http_workload(s: crate::workloads::WorkloadSummary) -> HttpWorkload {
    HttpWorkload {
        id: s.id,
        kind: s.kind,
        state: s.state.as_str().into(),
        pid: s.pid,
        ip: s.ip,
        dns_name: s.dns_name,
        vcpus: s.vcpus,
        memory_bytes: s.memory_bytes,
        command_line: s.command_line,
        log_path: s.log_path,
        message: s.message,
    }
}

pub fn build_http_router(svc: ControlService) -> Router {
    let auth_routes = auth_router(svc.auth.clone());
    let api_routes = Router::new()
        .route("/healthz", get(http_health))
        .route("/v1/status", get(http_status))
        .route("/v1/cluster/nodes", get(http_cluster_nodes))
        .route("/v1/workloads", get(http_list_workloads))
        .route("/v1/workloads/{id}/inspect", get(http_inspect_workload))
        .route("/v1/workloads/{id}/logs", get(http_workload_logs))
        .route("/v1/workloads/{id}/start", post(http_start_workload))
        .route("/v1/workloads/{id}/stop", post(http_stop_workload))
        .route("/v1/workloads/{id}/restart", post(http_restart_workload))
        .route("/v1/updates/check", get(http_check_updates))
        .route("/v1/updates/apply", post(http_apply_updates))
        .route("/v1/updates/snapshots", get(http_list_snapshots))
        .route("/v1/tokens", get(http_list_tokens).post(http_create_token))
        .route("/v1/tokens/{id}", delete(http_delete_token))
        .with_state(svc);

    api_routes.merge(auth_routes)
}
