use super::{ApiErr, api_err, sse_no_buffer_headers};
use crate::service::ControlService;
use crate::system::{
    HostSnapshot, SystemEvent, catalog_templates, configure_sso_files_and_start,
    control_host_service, probe_storage_pools, scan_local_images, spawn_component_install,
    spawn_image_pull,
};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::Json;
use futures_util::stream::{self, StreamExt};
use klyro_auth::Role;
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;

#[derive(Deserialize)]
pub(crate) struct PullImageBody {
    catalog_id: String,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
pub(crate) struct InstallComponentBody {
    component: String,
}

#[derive(Deserialize)]
pub(crate) struct BootstrapSsoBody {
    domain: String,
    #[serde(default = "default_admin_user")]
    admin_username: String,
    #[serde(default)]
    admin_email: String,
    admin_password: String,
}

fn default_admin_user() -> String {
    "admin".into()
}

pub(crate) async fn http_host(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<HostSnapshot>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let snap = tokio::task::spawn_blocking(HostSnapshot::collect)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(snap))
}

pub(crate) async fn http_install_component(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<InstallComponentBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let task_id = spawn_component_install(svc.tasks.clone(), body.component)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_control_service(
    State(svc): State<ControlService>,
    Path((name, action)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    let msg = control_host_service(&svc.tasks, &name, &action)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub(crate) async fn http_bootstrap_sso(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<BootstrapSsoBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if body.domain.trim().is_empty() || body.admin_password.len() < 8 {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "hostname/domain and an admin password (at least 8 characters) are required",
        ));
    }
    let url = configure_sso_files_and_start(
        body.domain.trim(),
        body.admin_username.trim(),
        body.admin_email.trim(),
        &body.admin_password,
    )
    .await
    .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    svc.tasks.record_instant(
        "sso.bootstrap",
        format!("Configured HTTPS & Authelia SSO ({url})"),
        "authelia",
        true,
        format!("Caddy + Authelia active at {url}"),
    );
    svc.tasks.notify_state_changed("host");
    Ok(Json(serde_json::json!({
        "ok": true,
        "public_url": url,
        "message": format!("Caddy HTTPS & Authelia SSO configured and started for {url}. Restart klyrod via systemd to enforce OIDC.")
    })))
}

pub(crate) async fn http_list_tasks(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    Ok(Json(serde_json::json!({ "tasks": svc.tasks.list() })))
}

pub(crate) async fn http_events_sse(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let rx = svc.tasks.subscribe();
    let initial = stream::once(async {
        let payload = serde_json::to_string(&SystemEvent::Heartbeat {
            ts_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        })
        .unwrap_or_default();
        Ok::<SseEvent, Infallible>(SseEvent::default().event("message").data(payload))
    });
    let live = BroadcastStream::new(rx).filter_map(|msg| async move {
        let Ok(ev) = msg else { return None };
        let payload = serde_json::to_string(&ev).ok()?;
        Some(Ok::<SseEvent, Infallible>(
            SseEvent::default().event("message").data(payload),
        ))
    });
    let sse = Sse::new(initial.chain(live))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

pub(crate) async fn http_storage(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let data_dir = svc.data_dir.clone();
    let (pools, local_images) = tokio::task::spawn_blocking(move || {
        (probe_storage_pools(), scan_local_images(&data_dir))
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut local_names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for img in &local_images {
        for alias in crate::system::images::image_match_aliases(&img.name) {
            local_names.insert(alias);
        }
    }
    let mut catalog = catalog_templates();
    for item in &mut catalog {
        let oci_ref = item.download_url.strip_prefix("oci:");
        if local_names.contains(&item.filename)
            || local_names.contains(&item.id)
            || oci_ref.is_some_and(|r| local_names.contains(r))
        {
            item.installed = true;
        }
    }

    Ok(Json(serde_json::json!({
        "pools": pools,
        "local_images": local_images,
        "catalog": catalog,
        "images_dir": svc.data_dir.join("images").display().to_string(),
    })))
}

#[derive(Deserialize, Default)]
pub(crate) struct RegistryQuery {
    #[serde(default)]
    kind: String, // "vm" | "lxc" | "oci"
    #[serde(default)]
    q: String,
}

#[derive(Deserialize, Default)]
pub(crate) struct OciTagsQuery {
    #[serde(default)]
    repo: String,
}

pub(crate) async fn http_search_registry(
    State(svc): State<ControlService>,
    axum::extract::Query(query): axum::extract::Query<RegistryQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let kind = query.kind.trim().to_ascii_lowercase();
    let q = query.q.trim().to_string();

    let mut items = match kind.as_str() {
        "lxc" => crate::system::registry::fetch_lxc_catalog(&q)
            .await
            .map_err(|e| api_err(StatusCode::BAD_GATEWAY, e))?,
        "oci" => crate::system::registry::search_oci_registry(&q)
            .await
            .map_err(|e| api_err(StatusCode::BAD_GATEWAY, e))?,
        _ => {
            let ql = q.to_ascii_lowercase();
            crate::system::registry::vm_catalog_items()
                .into_iter()
                .filter(|i| {
                    ql.is_empty()
                        || i.label.to_ascii_lowercase().contains(&ql)
                        || i.description.to_ascii_lowercase().contains(&ql)
                        || i.id.to_ascii_lowercase().contains(&ql)
                })
                .collect()
        }
    };

    let data_dir = svc.data_dir.clone();
    let local_images = tokio::task::spawn_blocking(move || scan_local_images(&data_dir))
        .await
        .unwrap_or_default();
    crate::system::registry::mark_installed(&mut items, &local_images);

    Ok(Json(serde_json::json!({
        "kind": if kind.is_empty() { "vm" } else { &kind },
        "query": q,
        "arch": crate::system::registry::host_lxc_arch(),
        "items": items,
    })))
}

pub(crate) async fn http_oci_tags(
    State(svc): State<ControlService>,
    axum::extract::Query(query): axum::extract::Query<OciTagsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let tags = crate::system::registry::fetch_oci_tags(&query.repo)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "repo": query.repo, "tags": tags })))
}

pub(crate) async fn http_pull_image(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<PullImageBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let id = body.catalog_id.trim().to_string();
    if id.is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "catalog_id or image name is required"));
    }
    let custom_url = if body.url.trim().is_empty() {
        None
    } else {
        Some(body.url.trim().to_string())
    };
    let task_id = spawn_image_pull(svc.data_dir.clone(), svc.tasks.clone(), id, custom_url);
    Ok(Json(serde_json::json!({ "task_id": task_id })))
}

pub(crate) async fn http_delete_image(
    State(svc): State<ControlService>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Admin)?;
    if name.contains('\\') || name.contains("..") {
        return Err(api_err(StatusCode::BAD_REQUEST, "invalid image name"));
    }
    let mut removed = false;
    if !name.contains('/') {
        for sub in ["images", "isos"] {
            let p = svc.data_dir.join(sub).join(&name);
            if p.is_file() {
                tokio::fs::remove_file(&p)
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                removed = true;
                break;
            }
        }
    }
    if !removed && name.contains(':') {
        if let Some(ctr) = crate::system::host::resolve_binary("ctr") {
            let st = tokio::process::Command::new(ctr)
                .args(["-n", "klyro", "images", "rm", &name])
                .status()
                .await
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if st.success() {
                removed = true;
            }
        }
    }
    if !removed {
        return Err(api_err(StatusCode::NOT_FOUND, format!("image '{name}' not found")));
    }
    svc.tasks.record_instant(
        "image.delete",
        format!("Delete local image '{name}'"),
        &name,
        true,
        "Removed image from local storage",
    );
    svc.tasks.notify_state_changed("storage");
    Ok(Json(serde_json::json!({ "deleted": name })))
}

