use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::cloud_mounts::{
    build_mount_spec, detect_mount_tools, mount_cloud_route, unmount_cloud_route,
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use klyro_core::manifest::OffloadRoute;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct CreateCloudMountBody {
    route_id: String,
    #[serde(default)]
    mount_path: Option<String>,
    #[serde(default = "default_cache_size")]
    cache_max_size: String,
    #[serde(default)]
    read_only: bool,
    #[serde(default = "default_true")]
    auto_mount: bool,
    #[serde(default = "default_true")]
    mount_now: bool,
}

fn default_cache_size() -> String {
    "10G".into()
}
fn default_true() -> bool {
    true
}

pub(crate) async fn http_list_cloud_mounts(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let (rclone_installed, fuse_installed) = detect_mount_tools();
    let mounts = svc.cloud_mounts.list_status();
    Ok(Json(serde_json::json!({
        "rclone_installed": rclone_installed,
        "fuse_installed": fuse_installed,
        "mounts": mounts,
    })))
}

pub(crate) async fn http_create_cloud_mount(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateCloudMountBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let route_id = body.route_id.trim().to_string();
    let bucket = {
        let st = svc.raft.state();
        match st.offloads.get(&route_id) {
            Some(OffloadRoute::S3(s3)) => s3.bucket.clone(),
            Some(_) => {
                return Err(api_err(
                    StatusCode::BAD_REQUEST,
                    format!("route '{route_id}' is not an S3 offload route"),
                ));
            }
            None => {
                return Err(api_err(
                    StatusCode::NOT_FOUND,
                    format!("S3 offload route '{route_id}' not found"),
                ));
            }
        }
    };

    let spec = build_mount_spec(
        route_id.clone(),
        bucket,
        body.mount_path,
        body.cache_max_size,
        body.read_only,
        body.auto_mount,
    )
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.cloud_mounts.upsert(spec.clone());

    let status = if body.mount_now {
        match mount_cloud_route(&svc, &route_id).await {
            Ok(st) => {
                svc.tasks.record_instant(
                    "cloud_mount.mount",
                    format!("Mount cloud filesystem '{route_id}'"),
                    &route_id,
                    true,
                    format!("Mounted at {}", st.spec.mount_path),
                );
                st
            }
            Err(e) => {
                svc.tasks.record_instant(
                    "cloud_mount.mount",
                    format!("Mount cloud filesystem '{route_id}'"),
                    &route_id,
                    false,
                    &e,
                );
                return Err(api_err(StatusCode::PRECONDITION_FAILED, e));
            }
        }
    } else {
        svc.cloud_mounts
            .list_status()
            .into_iter()
            .find(|m| m.spec.route_id == route_id)
            .ok_or_else(|| api_err(StatusCode::INTERNAL_SERVER_ERROR, "mount saved but not found"))?
    };

    svc.tasks.notify_state_changed("offloads");
    Ok(Json(serde_json::to_value(status).unwrap_or_default()))
}

pub(crate) async fn http_mount_cloud_route(
    State(svc): State<ControlService>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let status = mount_cloud_route(&svc, &route_id)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.notify_state_changed("offloads");
    Ok(Json(serde_json::to_value(status).unwrap_or_default()))
}

pub(crate) async fn http_unmount_cloud_route(
    State(svc): State<ControlService>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    unmount_cloud_route(&svc, &route_id)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    svc.tasks.notify_state_changed("offloads");
    Ok(Json(serde_json::json!({ "unmounted": true, "route_id": route_id })))
}

pub(crate) async fn http_delete_cloud_mount(
    State(svc): State<ControlService>,
    Path(route_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let _ = unmount_cloud_route(&svc, &route_id).await;
    svc.cloud_mounts.remove(&route_id);
    svc.tasks.notify_state_changed("offloads");
    Ok(Json(serde_json::json!({ "deleted": true, "route_id": route_id })))
}
