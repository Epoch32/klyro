use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::backups::engine::{
    delete_backup_and_objects, spawn_workload_backup, spawn_workload_restore,
};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;

#[derive(Deserialize, Default)]
pub(crate) struct ListBackupsQuery {
    #[serde(default)]
    workload_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct CreateBackupBody {
    workload_id: String,
    route_id: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize, Default)]
pub(crate) struct RestoreBackupBody {
    #[serde(default)]
    target_workload_id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct CreateScheduleBody {
    workload_id: String,
    route_id: String,
    #[serde(default = "default_interval")]
    interval_hours: u32,
    #[serde(default = "default_keep")]
    keep_last: usize,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_interval() -> u32 {
    24
}
fn default_keep() -> usize {
    7
}
fn default_true() -> bool {
    true
}

pub(crate) async fn http_list_backups(
    State(svc): State<ControlService>,
    Query(q): Query<ListBackupsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let filter = q.workload_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let snap = svc.backups.list(filter);
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

pub(crate) async fn http_create_backup(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateBackupBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_workload_backup(
        svc,
        body.workload_id.trim().to_string(),
        body.route_id.trim().to_string(),
        body.note.trim().to_string(),
        None,
    )
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_restore_backup(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<RestoreBackupBody>>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let target = body.and_then(|b| b.0.target_workload_id);
    let task_id = spawn_workload_restore(svc, id, target)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_delete_backup(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    delete_backup_and_objects(&svc, &id)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    svc.tasks.record_instant(
        "backup.delete",
        format!("Deleted backup '{id}'"),
        &id,
        true,
        "Removed backup record and encrypted S3 chunks",
    );
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub(crate) async fn http_create_backup_schedule(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateScheduleBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let sched = svc
        .backups
        .upsert_schedule(
            body.workload_id,
            body.route_id,
            body.interval_hours,
            body.keep_last,
            body.enabled,
        )
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.record_instant(
        "backup.schedule",
        format!("Scheduled backup for '{}'", sched.workload_id),
        &sched.id,
        true,
        format!(
            "Every {}h to {} (keep last {})",
            sched.interval_hours, sched.route_id, sched.keep_last
        ),
    );
    Ok(Json(serde_json::to_value(sched).unwrap_or_default()))
}

pub(crate) async fn http_delete_backup_schedule(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if !svc.backups.delete_schedule(&id) {
        return Err(api_err(
            StatusCode::NOT_FOUND,
            format!("backup schedule '{id}' not found"),
        ));
    }
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}
