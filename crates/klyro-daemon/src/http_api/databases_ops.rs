use super::databases::{build_db_view, load_db_password};
use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::host::binary_exists;
use crate::system::now_unix_ms;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use klyro_db::ops::{
    delete_backup, exec_query, rotate_live_password, spawn_backup, spawn_branch, spawn_restore,
    verify_backup,
};
use klyro_db::presets::{format_cli_command, format_connection_uri, format_env_snippet};
use klyro_db::runtime::sync_db_files_and_unit;
use klyro_db::{
    DbCredentialsView, DbInstanceRecord, DbStorageBackend, allocate_port, generate_db_password,
    load_backups, load_registry, resolve_client_host, save_registry, validate_db_id,
    vault_secret_path,
};
use klyro_raft::StateCommand;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct QueryBody {
    query: String,
}

#[derive(Deserialize, Default)]
pub(crate) struct BackupBody {
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
pub(crate) struct BranchBody {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ttl_hours: Option<u64>,
}

fn find_db(svc: &ControlService, id: &str) -> Result<DbInstanceRecord, ApiErr> {
    load_registry(&svc.data_dir)
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")))
}

pub(crate) async fn http_get_credentials(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<DbCredentialsView>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:credentials.read",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        true,
    )?;
    let rec = find_db(&svc, &id)?;
    let password = load_db_password(&svc, &rec)?;
    let host = resolve_client_host(&rec.host_bind);
    let uri = format_connection_uri(&rec, &host, &password);
    let cli_command = format_cli_command(&rec, &host, &password);
    let env_snippet = format_env_snippet(&rec, &host, &password);
    Ok(Json(DbCredentialsView {
        username: rec.username,
        password,
        database: rec.database,
        host,
        port: rec.port,
        tls_enabled: rec.tls_enabled,
        uri,
        cli_command,
        env_snippet,
    }))
}

pub(crate) async fn http_rotate_password(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:credentials.rotate",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        true,
    )?;
    let rec = find_db(&svc, &id)?;
    let old_pw = load_db_password(&svc, &rec)?;
    let new_pw = generate_db_password();
    rotate_live_password(&rec, &old_pw, &new_pw)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let sealed = svc
        .vault
        .seal(&rec.vault_secret_path, new_pw.as_bytes())
        .map_err(super::vault::vault_error_to_api)?;
    svc.raft
        .commit(StateCommand::PutSecret {
            path: rec.vault_secret_path.clone(),
            sealed,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if binary_exists("ctr") {
        let _ = sync_db_files_and_unit(&svc.data_dir, &rec, &new_pw);
    }
    svc.tasks.record_instant(
        "db.password.rotate",
        format!("Rotated password for '{}'", rec.name),
        &rec.id,
        true,
        "Vault secret updated and live engine credentials rotated",
    );
    Ok(Json(serde_json::json!({
        "rotated": true,
        "message": format!("Rotated password for '{}'", rec.name),
    })))
}

pub(crate) async fn http_query_database(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<QueryBody>,
) -> Result<Json<klyro_db::DbQueryResult>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:query",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let query = body.query.trim();
    if query.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "query cannot be empty"));
    }
    let rec = find_db(&svc, &id)?;
    let pw = load_db_password(&svc, &rec)?;
    let res = exec_query(&rec, &pw, query)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(res))
}

pub(crate) async fn http_list_backups(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:read",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let _ = find_db(&svc, &id)?;
    let backups = load_backups(&svc.data_dir, &id);
    Ok(Json(serde_json::json!({ "backups": backups })))
}

pub(crate) async fn http_create_backup(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Option<Json<BackupBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:backup",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let rec = find_db(&svc, &id)?;
    let pw = load_db_password(&svc, &rec)?;
    let notes = body.map(|b| b.0.notes).unwrap_or_default();
    let task_id = spawn_backup(svc.data_dir.clone(), svc.tasks.clone(), rec, pw, notes);
    Ok(Json(serde_json::json!({
        "task_id": task_id,
        "message": "Backup started in background",
    })))
}

pub(crate) async fn http_restore_backup(
    State(svc): State<ControlService>,
    Path((id, backup_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:restore",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        true,
    )?;
    let rec = find_db(&svc, &id)?;
    let pw = load_db_password(&svc, &rec)?;
    let backup = load_backups(&svc.data_dir, &id)
        .into_iter()
        .find(|b| b.id == backup_id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("backup '{backup_id}' not found")))?;
    let task_id = spawn_restore(svc.data_dir.clone(), svc.tasks.clone(), rec, pw, backup);
    Ok(Json(serde_json::json!({
        "task_id": task_id,
        "message": "Restore started in background",
    })))
}

pub(crate) async fn http_verify_backup(
    State(svc): State<ControlService>,
    Path((id, backup_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Result<Json<klyro_db::DbBackupRecord>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:backup",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let _ = find_db(&svc, &id)?;
    let updated = verify_backup(&svc.data_dir, &id, &backup_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.notify_state_changed("databases");
    Ok(Json(updated))
}

pub(crate) async fn http_delete_backup(
    State(svc): State<ControlService>,
    Path((id, backup_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:backup",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let _ = find_db(&svc, &id)?;
    delete_backup(&svc.data_dir, &id, &backup_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.notify_state_changed("databases");
    Ok(Json(serde_json::json!({ "deleted": true, "id": backup_id })))
}

pub(crate) async fn http_branch_database(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<BranchBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:branch",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let parent = find_db(&svc, &id)?;
    let new_id = validate_db_id(&body.id).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let mut reg = load_registry(&svc.data_dir);
    if reg.iter().any(|r| r.id == new_id) {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("database '{new_id}' already exists"),
        ));
    }

    let parent_pw = load_db_password(&svc, &parent)?;
    let secret_path = vault_secret_path(&new_id);
    // Cloned database files carry the parent's internal auth credentials until rotated.
    let sealed = svc
        .vault
        .seal(&secret_path, parent_pw.as_bytes())
        .map_err(super::vault::vault_error_to_api)?;
    svc.raft
        .commit(StateCommand::PutSecret {
            path: secret_path.clone(),
            sealed,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let zfs_dataset = if parent.storage_backend == DbStorageBackend::ZfsDataset {
        parent.zfs_dataset.as_deref().map(|ds| {
            let prefix = ds.rsplit_once('/').map(|(p, _)| p).unwrap_or(ds);
            format!("{prefix}/{new_id}")
        })
    } else {
        None
    };
    let parent_snapshot = if parent.storage_backend == DbStorageBackend::ZfsDataset {
        parent
            .zfs_dataset
            .as_deref()
            .map(|ds| format!("{ds}@branch-{new_id}"))
    } else {
        None
    };
    let now = now_unix_ms();
    let expires_at_ms = body
        .ttl_hours
        .filter(|h| *h > 0)
        .map(|h| now.saturating_add(h.saturating_mul(3_600_000)));
    let new_port = allocate_port(&reg, parent.engine);
    let new_rec = DbInstanceRecord {
        id: new_id.clone(),
        name: if body.name.trim().is_empty() {
            format!("{} (branch {new_id})", parent.name)
        } else {
            body.name.trim().to_string()
        },
        port: new_port,
        vault_secret_path: secret_path,
        zfs_dataset,
        parent_id: Some(parent.id.clone()),
        parent_snapshot,
        expires_at_ms,
        autostart: expires_at_ms.is_none(),
        created_at_ms: now,
        last_backup_at_ms: None,
        last_verified_at_ms: None,
        ..parent.clone()
    };

    reg.push(new_rec.clone());
    save_registry(&svc.data_dir, &reg)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.notify_state_changed("databases");

    let task_id = if binary_exists("ctr") {
        Some(spawn_branch(
            svc.data_dir.clone(),
            svc.tasks.clone(),
            parent,
            new_rec.clone(),
            parent_pw,
        ))
    } else {
        None
    };
    let view = build_db_view(&svc.data_dir, new_rec).await;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "database": view,
            "task_id": task_id,
            "message": format!("Created branch '{new_id}' on port {new_port}"),
        })),
    ))
}
