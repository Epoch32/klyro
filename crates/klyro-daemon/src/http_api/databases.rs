use super::databases_ops::{
    http_branch_database, http_create_backup, http_delete_backup, http_get_credentials,
    http_list_backups, http_query_database, http_restore_backup, http_rotate_password,
    http_verify_backup,
};
use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::host::binary_exists;
use crate::system::now_unix_ms;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use klyro_db::ops::list_zfs_parent_datasets;
use klyro_db::presets::{builtin_presets, find_preset, format_connection_uri, oci_image_for};
use klyro_db::runtime::{
    control_db, probe_db_health, probe_db_state, spawn_deploy_db, sync_db_files_and_unit,
    tail_db_logs, teardown_db,
};
use klyro_db::{
    DbEngine, DbInstanceRecord, DbInstanceView, DbStorageBackend, allocate_port,
    generate_db_password, instance_dir, load_backups, load_registry, resolve_client_host,
    save_registry, validate_db_id, validate_db_identifier, validate_host_bind,
    validate_zfs_dataset, vault_secret_path,
};
use klyro_raft::StateCommand;
use serde::Deserialize;

#[derive(Deserialize)]
struct CreateDatabaseBody {
    id: String,
    #[serde(default)]
    name: String,
    engine: DbEngine,
    #[serde(default)]
    version: String,
    #[serde(default)]
    host_bind: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    username: String,
    #[serde(default)]
    database: String,
    #[serde(default)]
    cpus: u32,
    #[serde(default)]
    mem_mib: u64,
    #[serde(default)]
    max_connections: u32,
    #[serde(default)]
    maxmemory_policy: String,
    #[serde(default)]
    tls_enabled: bool,
    #[serde(default)]
    zfs_parent: String,
    #[serde(default = "klyro_core::default_true")]
    autostart: bool,
    #[serde(default = "klyro_core::default_true")]
    auto_start_now: bool,
}

#[derive(Deserialize)]
struct UpdateDatabaseBody {
    name: Option<String>,
    host_bind: Option<String>,
    cpus: Option<u32>,
    mem_mib: Option<u64>,
    max_connections: Option<u32>,
    maxmemory_policy: Option<String>,
    tls_enabled: Option<bool>,
    autostart: Option<bool>,
}

#[derive(Deserialize)]
struct DeleteDatabaseQuery {
    #[serde(default)]
    purge: bool,
}

#[derive(Deserialize)]
struct DbActionBody {
    action: String,
}

#[derive(Deserialize)]
struct DbLogsQuery {
    #[serde(default = "default_log_lines")]
    lines: usize,
}

fn default_log_lines() -> usize {
    160
}

pub(crate) fn load_db_password(
    svc: &ControlService,
    rec: &DbInstanceRecord,
) -> Result<String, ApiErr> {
    let sealed = svc
        .raft
        .state()
        .secrets
        .get(&rec.vault_secret_path)
        .cloned()
        .ok_or_else(|| {
            api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Vault secret '{}' not found", rec.vault_secret_path),
            )
        })?;
    let raw = svc
        .vault
        .unseal(&rec.vault_secret_path, &sealed)
        .map_err(super::vault::vault_error_to_api)?;
    String::from_utf8(raw)
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "invalid UTF-8 DB password"))
}

pub(crate) async fn build_db_view(
    data_dir: &std::path::Path,
    rec: DbInstanceRecord,
) -> DbInstanceView {
    let state = probe_db_state(&rec.id);
    let health = probe_db_health(&rec, data_dir).await;
    let backups_count = load_backups(data_dir, &rec.id).len();
    let ddir = instance_dir(data_dir, &rec.id).display().to_string();
    let host = resolve_client_host(&rec.host_bind);
    let redacted = format_connection_uri(&rec, &host, "••••••••");
    DbInstanceView {
        record: rec,
        state,
        data_dir: ddir,
        health,
        backups_count,
        connection_uri_redacted: redacted,
    }
}

async fn http_databases_catalog(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:read",
        klyro_rbac::ResourceKind::Database,
        None,
        false,
    )?;
    let zfs_parents = list_zfs_parent_datasets().await;
    Ok(Json(serde_json::json!({
        "containerd_installed": binary_exists("ctr"),
        "zfs_installed": binary_exists("zfs"),
        "zfs_parents": zfs_parents,
        "presets": builtin_presets(),
    })))
}

async fn http_list_databases(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:read",
        klyro_rbac::ResourceKind::Database,
        None,
        false,
    )?;
    let reg = load_registry(&svc.data_dir);
    let mut databases = Vec::with_capacity(reg.len());
    for rec in reg {
        databases.push(build_db_view(&svc.data_dir, rec).await);
    }
    Ok(Json(serde_json::json!({
        "containerd_installed": binary_exists("ctr"),
        "databases": databases,
    })))
}

async fn http_get_database(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<DbInstanceView>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:read",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")))?;
    Ok(Json(build_db_view(&svc.data_dir, rec).await))
}

async fn http_create_database(
    State(svc): State<ControlService>,
    headers: axum::http::HeaderMap,
    Json(body): Json<CreateDatabaseBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiErr> {
    let id = validate_db_id(&body.id).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    super::authorize_permission(
        &svc,
        &headers,
        "databases:create",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let mut reg = load_registry(&svc.data_dir);
    if reg.iter().any(|r| r.id == id) {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("database '{id}' already exists"),
        ));
    }
    let preset = find_preset(body.engine);
    let version = if body.version.trim().is_empty() {
        preset.default_version.clone()
    } else {
        body.version.trim().to_string()
    };
    let oci_image =
        oci_image_for(body.engine, &version).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let host_bind =
        validate_host_bind(&body.host_bind).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let port = match body.port {
        Some(p) if p >= 1024 => {
            if reg.iter().any(|r| r.port == p) {
                return Err(api_err(
                    StatusCode::CONFLICT,
                    format!("port {p} is already assigned to another managed database"),
                ));
            }
            p
        }
        Some(_) => {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "port must be >= 1024 (or omitted for auto-assignment)",
            ));
        }
        None => allocate_port(&reg, body.engine),
    };
    let username = if body.engine == DbEngine::Valkey {
        "default".into()
    } else if body.username.trim().is_empty() {
        preset.default_user.clone()
    } else {
        validate_db_identifier(&body.username, "username")
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
    };
    let database = if body.engine == DbEngine::Valkey {
        "0".into()
    } else if body.database.trim().is_empty() {
        preset.default_database.clone()
    } else {
        validate_db_identifier(&body.database, "database name")
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?
    };
    let (storage_backend, zfs_dataset) = if body.zfs_parent.trim().is_empty() {
        (DbStorageBackend::Directory, None)
    } else {
        let parent = validate_zfs_dataset(&body.zfs_parent)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
        (DbStorageBackend::ZfsDataset, Some(format!("{parent}/{id}")))
    };

    let secret_path = vault_secret_path(&id);
    let password = generate_db_password();
    let sealed = svc
        .vault
        .seal(&secret_path, password.as_bytes())
        .map_err(super::vault::vault_error_to_api)?;
    svc.raft
        .commit(StateCommand::PutSecret {
            path: secret_path.clone(),
            sealed,
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let name = if body.name.trim().is_empty() {
        format!("{} ({id})", preset.name)
    } else {
        body.name.trim().to_string()
    };
    let rec = DbInstanceRecord {
        id: id.clone(),
        name,
        engine: body.engine,
        version,
        oci_image,
        host_bind,
        port,
        username,
        database,
        vault_secret_path: secret_path,
        cpus: if body.cpus > 0 { body.cpus } else { preset.recommended_cpus },
        mem_mib: if body.mem_mib > 0 { body.mem_mib } else { preset.recommended_mem_mib },
        max_connections: if body.max_connections > 0 { body.max_connections } else { 100 },
        maxmemory_policy: if body.maxmemory_policy.trim().is_empty() {
            "allkeys-lru".into()
        } else {
            body.maxmemory_policy.trim().to_string()
        },
        tls_enabled: body.tls_enabled,
        storage_backend,
        zfs_dataset,
        parent_id: None,
        parent_snapshot: None,
        expires_at_ms: None,
        autostart: body.autostart,
        created_at_ms: now_unix_ms(),
        last_backup_at_ms: None,
        last_verified_at_ms: None,
    };

    reg.push(rec.clone());
    save_registry(&svc.data_dir, &reg)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.notify_state_changed("databases");

    let task_id = if binary_exists("ctr") {
        Some(spawn_deploy_db(
            svc.data_dir.clone(),
            svc.tasks.clone(),
            rec.clone(),
            password,
            body.auto_start_now,
        ))
    } else {
        None
    };
    let message = if task_id.is_some() {
        format!("Deploying managed {} '{}'", preset.name, rec.name)
    } else {
        format!(
            "Created '{}' (credentials sealed in Vault); install containerd to start it",
            rec.name
        )
    };
    let view = build_db_view(&svc.data_dir, rec).await;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "database": view,
            "task_id": task_id,
            "message": message,
        })),
    ))
}

async fn http_update_database(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<UpdateDatabaseBody>,
) -> Result<Json<DbInstanceView>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:update",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let mut reg = load_registry(&svc.data_dir);
    let idx = reg
        .iter()
        .position(|r| r.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")))?;
    if let Some(name) = body.name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            reg[idx].name = trimmed.to_string();
        }
    }
    if let Some(bind) = body.host_bind {
        reg[idx].host_bind =
            validate_host_bind(&bind).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    }
    if let Some(cpus) = body.cpus {
        reg[idx].cpus = cpus;
    }
    if let Some(mem) = body.mem_mib {
        reg[idx].mem_mib = mem;
    }
    if let Some(mc) = body.max_connections {
        reg[idx].max_connections = mc;
    }
    if let Some(pol) = body.maxmemory_policy {
        let trimmed = pol.trim();
        if !trimmed.is_empty() {
            reg[idx].maxmemory_policy = trimmed.to_string();
        }
    }
    if let Some(tls) = body.tls_enabled {
        reg[idx].tls_enabled = tls;
    }
    if let Some(auto) = body.autostart {
        reg[idx].autostart = auto;
    }
    let updated = reg[idx].clone();
    save_registry(&svc.data_dir, &reg)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if binary_exists("ctr")
        && let Ok(pw) = load_db_password(&svc, &updated)
    {
        let _ = sync_db_files_and_unit(&svc.data_dir, &updated, &pw);
    }
    svc.tasks.notify_state_changed("databases");
    Ok(Json(build_db_view(&svc.data_dir, updated).await))
}

async fn http_delete_database(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DeleteDatabaseQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:delete",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        true,
    )?;
    let mut reg = load_registry(&svc.data_dir);
    let idx = reg
        .iter()
        .position(|r| r.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")))?;
    let removed = reg.remove(idx);
    save_registry(&svc.data_dir, &reg)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    teardown_db(&svc.data_dir, &removed, q.purge).await;
    let _ = svc
        .raft
        .commit(StateCommand::DeleteSecret {
            path: removed.vault_secret_path,
        })
        .await;
    svc.tasks.notify_state_changed("databases");
    Ok(Json(serde_json::json!({ "deleted": true, "id": id, "purged": q.purge })))
}

async fn http_database_action(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<DbActionBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    super::authorize_permission(
        &svc,
        &headers,
        "databases:power",
        klyro_rbac::ResourceKind::Database,
        Some(&id),
        false,
    )?;
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")))?;
    let password = load_db_password(&svc, &rec)?;
    let (message, task_id) = control_db(&svc.data_dir, &svc.tasks, &rec, &password, &body.action)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "message": message, "task_id": task_id })))
}

async fn http_database_logs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DbLogsQuery>,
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
    if !load_registry(&svc.data_dir).iter().any(|r| r.id == id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("database '{id}' not found")));
    }
    let logs = tail_db_logs(&svc.data_dir, &id, q.lines);
    Ok(Json(serde_json::json!({ "logs": logs })))
}

pub(crate) fn databases_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/databases/catalog", get(http_databases_catalog))
        .route("/v1/databases", get(http_list_databases).post(http_create_database))
        .route(
            "/v1/databases/{id}",
            get(http_get_database)
                .put(http_update_database)
                .delete(http_delete_database),
        )
        .route("/v1/databases/{id}/action", post(http_database_action))
        .route("/v1/databases/{id}/credentials", get(http_get_credentials))
        .route("/v1/databases/{id}/rotate-password", post(http_rotate_password))
        .route("/v1/databases/{id}/logs", get(http_database_logs))
        .route("/v1/databases/{id}/query", post(http_query_database))
        .route(
            "/v1/databases/{id}/backups",
            get(http_list_backups).post(http_create_backup),
        )
        .route(
            "/v1/databases/{id}/backups/{backup_id}/restore",
            post(http_restore_backup),
        )
        .route(
            "/v1/databases/{id}/backups/{backup_id}/verify",
            post(http_verify_backup),
        )
        .route(
            "/v1/databases/{id}/backups/{backup_id}",
            delete(http_delete_backup),
        )
        .route("/v1/databases/{id}/branch", post(http_branch_database))
}
