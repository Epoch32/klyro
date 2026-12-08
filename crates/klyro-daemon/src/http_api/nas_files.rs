use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::nas::files::{
    create_signed_download_token, discover_nas_roots, extract_archive_safe, find_root_path,
    guess_mime, list_directory, resolve_safe_path, verify_signed_download_token,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct PathQuery {
    root: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    inline: bool,
}

#[derive(Debug, Deserialize)]
struct WriteFileBody {
    root: String,
    path: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct MkdirBody {
    root: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct RenameBody {
    root: String,
    from: String,
    to: String,
}

#[derive(Debug, Deserialize)]
struct ChmodBody {
    root: String,
    path: String,
    mode: String,
}

#[derive(Debug, Deserialize)]
struct ExtractBody {
    root: String,
    path: String,
    #[serde(default)]
    dest: String,
}

#[derive(Debug, Deserialize)]
struct SignLinkBody {
    root: String,
    path: String,
    #[serde(default = "default_ttl")]
    ttl_seconds: u64,
}

fn default_ttl() -> u64 {
    3600
}

pub(crate) fn nas_files_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/nas/files/roots", get(http_nas_roots))
        .route("/v1/nas/files", get(http_nas_list).delete(http_nas_delete))
        .route("/v1/nas/files/read", get(http_nas_read))
        .route("/v1/nas/files/write", put(http_nas_write))
        .route("/v1/nas/files/mkdir", post(http_nas_mkdir))
        .route("/v1/nas/files/rename", post(http_nas_rename))
        .route("/v1/nas/files/chmod", post(http_nas_chmod))
        .route("/v1/nas/files/extract", post(http_nas_extract))
        .route(
            "/v1/nas/files/upload",
            post(http_nas_upload).layer(DefaultBodyLimit::max(256 * 1024 * 1024)),
        )
        .route("/v1/nas/files/download", get(http_nas_download))
        .route("/v1/nas/files/sign-link", post(http_nas_sign_link))
        .route("/v1/nas/dl/{token}", get(http_nas_signed_download))
}

async fn http_nas_roots(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let data_dir = svc.data_dir.clone();
    let roots = tokio::task::spawn_blocking(move || discover_nas_roots(&data_dir))
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "roots": roots })))
}

async fn http_nas_list(
    State(svc): State<ControlService>,
    Query(q): Query<PathQuery>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let data_dir = svc.data_dir.clone();
    let root_id = q.root.clone();
    let rel_path = q.path.clone();
    let entries = tokio::task::spawn_blocking(move || {
        let root = find_root_path(&data_dir, &root_id).map_err(|e| (StatusCode::NOT_FOUND, e))?;
        list_directory(&root, &rel_path).map_err(|e| (StatusCode::BAD_REQUEST, e))
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|(code, e)| api_err(code, e))?;
    Ok(Json(serde_json::json!({
        "root": q.root,
        "path": q.path,
        "entries": entries
    })))
}

async fn http_nas_read(
    State(svc): State<ControlService>,
    Query(q): Query<PathQuery>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &q.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &q.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e.to_string()))?;
    if meta.len() > 2 * 1024 * 1024 {
        return Err(api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file exceeds 2 MiB text preview limit",
        ));
    }
    let bytes = tokio::fs::read(&target)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let content = String::from_utf8_lossy(&bytes).to_string();
    Ok(Json(serde_json::json!({ "content": content, "size_bytes": meta.len() })))
}

async fn http_nas_write(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<WriteFileBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &body.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    tokio::fs::write(&target, body.content.as_bytes())
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_nas_mkdir(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<MkdirBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &body.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    tokio::fs::create_dir_all(&target)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_nas_rename(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<RenameBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let from = resolve_safe_path(&root, &body.from)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let to = resolve_safe_path(&root, &body.to)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    tokio::fs::rename(&from, &to)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_nas_chmod(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<ChmodBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &body.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let parsed = u32::from_str_radix(body.mode.trim(), 8)
        .map_err(|_| api_err(StatusCode::BAD_REQUEST, "mode must be octal like 0644 or 0755"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&target, std::fs::Permissions::from_mode(parsed & 0o7777))
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_nas_extract(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<ExtractBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let message = extract_archive_safe(&root, &body.path, &body.dest)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

async fn http_nas_delete(
    State(svc): State<ControlService>,
    Query(q): Query<PathQuery>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if q.path.trim().is_empty() {
        return Err(api_err(StatusCode::BAD_REQUEST, "cannot delete root directory"));
    }
    let root = find_root_path(&svc.data_dir, &q.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &q.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if target.is_dir() {
        tokio::fs::remove_dir_all(&target)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        tokio::fs::remove_file(&target)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_nas_upload(
    State(svc): State<ControlService>,
    Query(q): Query<PathQuery>,
    _auth: super::RequireAdmin,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &q.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &q.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    tokio::fs::write(&target, &body)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true, "bytes": body.len() })))
}

async fn serve_file_response(target: &std::path::Path, inline: bool) -> Response {
    let Ok((body, len)) = crate::http_api::stream_file_body(target).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = guess_mime(target);
    let fname = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download")
        .replace('"', "");
    let disp = if inline {
        format!("inline; filename=\"{fname}\"")
    } else {
        format!("attachment; filename=\"{fname}\"")
    };
    let mut resp = Response::new(body);
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    if let Some(len) = len
        && let Ok(hv) = HeaderValue::from_str(&len.to_string())
    {
        resp.headers_mut().insert(CONTENT_LENGTH, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&disp) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, hv);
    }
    resp
}

async fn http_nas_download(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
    Query(q): Query<PathQuery>,
) -> Result<Response, ApiErr> {
    let root = find_root_path(&svc.data_dir, &q.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &q.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(serve_file_response(&target, q.inline).await)
}

async fn http_nas_sign_link(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<SignLinkBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let root = find_root_path(&svc.data_dir, &body.root)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &body.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    if !target.is_file() {
        return Err(api_err(StatusCode::BAD_REQUEST, "signed links require a file"));
    }
    let (token, expires_ms) =
        create_signed_download_token(&svc.vault, &body.root, &body.path, body.ttl_seconds)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "token": token,
        "url_path": format!("/v1/nas/dl/{token}"),
        "expires_ms": expires_ms
    })))
}

async fn http_nas_signed_download(
    State(svc): State<ControlService>,
    Path(token): Path<String>,
) -> Result<Response, ApiErr> {
    let claims = verify_signed_download_token(&svc.vault, &token)
        .map_err(|_| api_err(StatusCode::FORBIDDEN, "Invalid or expired download link"))?;
    let root = find_root_path(&svc.data_dir, &claims.root_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let target = resolve_safe_path(&root, &claims.rel_path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(serve_file_response(&target, false).await)
}
