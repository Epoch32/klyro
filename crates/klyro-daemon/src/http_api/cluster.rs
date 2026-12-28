use super::{ApiErr, api_err};
use crate::service::{ControlService, ManifestApplyErr, is_valid_secret_path};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use klyro_auth::Role;
use klyro_core::validate::Severity;
use klyro_raft::StateCommand;
use klyro_updater::{ApplyOptions, UpdateChannel};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize)]
pub(crate) struct InstalledPacks {
    games: bool,
    party: bool,
}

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
    packs: InstalledPacks,
    vault_sealed: bool,
    sealed_boot: bool,
}

#[derive(Deserialize, Default)]
pub(crate) struct ApplyUpdateBody {
    #[serde(default)]
    klyro_only: bool,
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

pub(crate) async fn http_list_secrets(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let paths: Vec<String> = svc.raft.state().secrets.keys().cloned().collect();
    Ok(Json(serde_json::json!({ "paths": paths })))
}

pub(crate) async fn http_put_secret(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<PutSecretBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let path = body.path.trim().trim_start_matches("vault://");
    super::authorize_permission(
        &svc,
        &headers,
        "vault:write",
        klyro_rbac::ResourceKind::Secret,
        Some(path),
        true,
    )?;
    if !is_valid_secret_path(path) {
        return Err(api_err(StatusCode::BAD_REQUEST, format!("invalid secret path '{path}'")));
    }
    let sealed = svc
        .vault
        .seal(path, body.value.as_bytes())
        .map_err(super::vault::vault_error_to_api)?;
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
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !is_valid_secret_path(&path) {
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
    _auth: super::RequireAdmin,
    Json(body): Json<JoinClusterBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireAdmin,
    Json(body): Json<SetChannelBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let ch: UpdateChannel = body
        .channel
        .parse()
        .map_err(|e: klyro_updater::UpdaterError| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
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
    _auth: super::RequireAdmin,
    Json(body): Json<ApplyManifestsBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let files: Vec<(PathBuf, String)> = body
        .files
        .into_iter()
        .map(|f| (PathBuf::from(f.path), f.toml_content))
        .collect();
    let outcome = svc
        .apply_manifest_bundle(files, body.dry_run)
        .await
        .map_err(|e| match e {
            ManifestApplyErr::Invalid(m) => api_err(StatusCode::BAD_REQUEST, m),
            ManifestApplyErr::Internal(m) => api_err(StatusCode::INTERNAL_SERVER_ERROR, m),
        })?;
    let diagnostics: Vec<_> = outcome
        .report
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

    if !outcome.applied {
        return Ok(Json(serde_json::json!({
            "applied": false,
            "ok": outcome.report.is_ok(),
            "diagnostics": diagnostics,
            "providers": outcome.report.providers_count,
            "offloads": outcome.report.offloads_count,
            "workloads": outcome.report.workloads_count,
        })));
    }

    Ok(Json(serde_json::json!({
        "applied": true,
        "ok": true,
        "raft_index": outcome.raft_index,
        "diagnostics": diagnostics,
    })))
}

pub(crate) async fn http_rollback_update(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<RollbackBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let res = svc
        .updater
        .rollback_snapshot(&body.snapshot_id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

pub(crate) async fn http_status(
    State(svc): State<ControlService>,
    super::AuthUser(user): super::AuthUser,
) -> Result<Json<HttpStatus>, ApiErr> {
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
        packs: InstalledPacks {
            games: std::path::Path::new("/etc/klyro/packs/games.enabled").exists(),
            party: std::path::Path::new("/etc/klyro/packs/party.enabled").exists(),
        },
        vault_sealed: svc.vault.is_sealed(),
        sealed_boot: svc.keystore.sealed_path().is_file(),
    }))
}

pub(crate) async fn http_cluster_nodes(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let res = svc
        .updater
        .check_updates()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

pub(crate) async fn http_apply_updates(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    body: Option<Json<ApplyUpdateBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let opts = body.map(|b| b.0).unwrap_or_default();
    let quorum = svc.quorum_context();
    let res = svc
        .updater
        .apply_updates(
            ApplyOptions {
                klyro_only: opts.klyro_only,
                dry_run: opts.dry_run,
                skip_snapshot: opts.skip_snapshot,
                force: opts.force,
            },
            quorum,
        )
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

pub(crate) async fn http_list_snapshots(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let snaps = svc
        .updater
        .list_snapshots()
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e.to_string()))?;
    Ok(Json(serde_json::json!({ "snapshots": snaps })))
}

pub(crate) async fn http_list_tokens(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    Ok(Json(serde_json::json!({ "tokens": svc.auth.tokens.list() })))
}

pub(crate) async fn http_create_token(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<CreateTokenBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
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
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let revoked = svc.auth.tokens.revoke(&id);
    Ok(Json(serde_json::json!({ "revoked": revoked })))
}

pub(crate) async fn http_join_token(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let (_, members) = svc.cluster_members();
    let next_id = members.iter().map(|m| m.node_id).max().unwrap_or(1) + 1;
    let label = format!("node-join-{next_id}");
    let (token, record) = svc.auth.tokens.create(label, Role::Admin);
    let leader_grpc = svc.grpc_addr.clone();
    let command = format!(
        "klyroctl --endpoint https://{leader_grpc} cluster join --node-id {next_id} --addr <NEW_NODE_IP>:50051 --token {token}"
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

