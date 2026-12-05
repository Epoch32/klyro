use super::{ApiErr, api_err};
use crate::service::ControlService;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use nexus_auth::Role;
use nexus_core::validate::{ConfigBundle, Severity};
use nexus_raft::StateCommand;
use nexus_updater::{ApplyOptions, QuorumContext, UpdateChannel};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize)]
pub(crate) struct HttpStatus {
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

#[derive(Deserialize, Default)]
pub(crate) struct ApplyUpdateBody {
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
pub(crate) struct CreateTokenBody {
    label: String,
    role: String,
}

#[derive(Deserialize)]
pub(crate) struct RollbackBody {
    snapshot_id: String,
}

#[derive(Deserialize)]
pub(crate) struct PutSecretBody {
    path: String,
    value: String,
}

#[derive(Deserialize)]
pub(crate) struct JoinClusterBody {
    node_id: u64,
    addr: String,
}

#[derive(Deserialize)]
pub(crate) struct SetChannelBody {
    channel: String,
    #[serde(default)]
    repo_url: String,
}

#[derive(Deserialize)]
pub(crate) struct ManifestFileBody {
    path: String,
    toml_content: String,
}

#[derive(Deserialize)]
pub(crate) struct ApplyManifestsBody {
    files: Vec<ManifestFileBody>,
    #[serde(default)]
    dry_run: bool,
}

fn valid_secret_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

pub(crate) async fn http_list_secrets(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let paths: Vec<String> = svc.raft.state().secrets.keys().cloned().collect();
    Ok(Json(serde_json::json!({ "paths": paths })))
}

pub(crate) async fn http_put_secret(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<PutSecretBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let path = body.path.trim().trim_start_matches("vault://");
    if !valid_secret_path(path) {
        return Err(api_err(StatusCode::BAD_REQUEST, format!("invalid secret path '{path}'")));
    }
    let sealed = svc
        .vault
        .seal(path, body.value.as_bytes())
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let (raft_index, _) = svc
        .raft
        .commit(StateCommand::PutSecret {
            path: path.to_string(),
            sealed,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());
    Ok(Json(serde_json::json!({
        "vault_uri": format!("vault://{path}"),
        "raft_index": raft_index,
    })))
}

pub(crate) async fn http_delete_secret(
    State(svc): State<ControlService>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if !valid_secret_path(&path) {
        return Err(api_err(StatusCode::BAD_REQUEST, format!("invalid secret path '{path}'")));
    }
    svc.raft
        .commit(StateCommand::DeleteSecret { path: path.clone() })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "deleted": true, "path": path })))
}

pub(crate) async fn http_join_cluster(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<JoinClusterBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    svc.raft
        .add_voter(body.node_id, body.addr.trim().to_string())
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "joined": true,
        "node_id": body.node_id,
        "leader_id": svc.raft.status().leader_id.unwrap_or(0),
    })))
}

pub(crate) async fn http_set_channel(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<SetChannelBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let ch: UpdateChannel = body
        .channel
        .parse()
        .map_err(|e: nexus_updater::UpdaterError| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let repo_url = (!body.repo_url.trim().is_empty()).then_some(body.repo_url);
    let cfg = svc
        .updater
        .set_channel(ch, repo_url)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "channel": cfg.channel.as_str(),
        "repo_url": cfg.repo_url,
    })))
}

pub(crate) async fn http_apply_manifests(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<ApplyManifestsBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let files: Vec<(PathBuf, String)> = body
        .files
        .into_iter()
        .map(|f| (PathBuf::from(f.path), f.toml_content))
        .collect();
    let bundle = ConfigBundle::load_in_memory(&files)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let report = bundle.validate();
    let diagnostics: Vec<_> = report
        .diagnostics
        .iter()
        .map(|d| {
            serde_json::json!({
                "severity": match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                },
                "file": d.file.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                "subject": d.subject,
                "message": d.message,
            })
        })
        .collect();

    if !report.is_ok() || body.dry_run {
        return Ok(Json(serde_json::json!({
            "applied": false,
            "ok": report.is_ok(),
            "diagnostics": diagnostics,
            "providers": bundle.providers.len(),
            "offloads": bundle.offloads.len(),
            "workloads": bundle.workloads.len(),
        })));
    }

    let providers = bundle
        .providers
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();
    let offloads = bundle
        .offloads
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();
    let workloads = bundle
        .workloads
        .into_iter()
        .map(|(k, (_, v))| (k.as_str().to_string(), v))
        .collect();

    let (raft_index, _) = svc
        .raft
        .commit(StateCommand::ApplyBundle {
            providers,
            offloads,
            workloads,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = svc.sync_live_engines(&svc.raft.state());

    Ok(Json(serde_json::json!({
        "applied": true,
        "ok": true,
        "raft_index": raft_index,
        "diagnostics": diagnostics,
    })))
}

pub(crate) async fn http_rollback_update(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<RollbackBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let res = svc
        .updater
        .rollback_snapshot(&body.snapshot_id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

pub(crate) async fn http_status(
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

pub(crate) async fn http_cluster_nodes(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (leader, members) = svc.cluster_members();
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

pub(crate) async fn http_check_updates(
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

pub(crate) async fn http_apply_updates(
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

pub(crate) async fn http_list_snapshots(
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

pub(crate) async fn http_list_tokens(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    Ok(Json(serde_json::json!({ "tokens": svc.auth.tokens.list() })))
}

pub(crate) async fn http_create_token(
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

pub(crate) async fn http_delete_token(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let revoked = svc.auth.tokens.revoke(&id);
    Ok(Json(serde_json::json!({ "revoked": revoked })))
}

pub(crate) async fn http_join_token(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let (_, members) = svc.cluster_members();
    let next_id = members.iter().map(|m| m.node_id).max().unwrap_or(1) + 1;
    let label = format!("node-join-{next_id}");
    let (token, record) = svc.auth.tokens.create(label, Role::Admin);
    let leader_grpc = svc.grpc_addr.clone();
    let command = format!(
        "nexusctl --endpoint https://{leader_grpc} cluster join --node-id {next_id} --addr <NEW_NODE_IP>:50051 --token {token}"
    );
    svc.tasks.record_instant(
        "cluster.join_token",
        format!("Issued join token for node-{next_id}"),
        format!("node-{next_id}"),
        true,
        "Generated copyable cluster join command",
    );
    Ok(Json(serde_json::json!({
        "next_node_id": next_id,
        "leader_addr": leader_grpc,
        "token": token,
        "token_id": record.id,
        "command": command,
    })))
}

