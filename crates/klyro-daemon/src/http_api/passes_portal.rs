use super::party::extract_bearer_or_query;
use super::{ApiErr, api_err, stream_file_body};
use crate::service::ControlService;
use crate::system::games::load_registry;
use crate::system::games::presets::steam_artwork;
use crate::system::games::runtime::{control_game_server, probe_server_state, query_a2s_info};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use klyro_auth::{GuestPassSessionClaims, PassScope};
use klyro_core::util::{MissingPathPolicy, resolve_safe_path};
use serde::Deserialize;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Deserialize)]
pub(super) struct PassTokenQuery {
    #[serde(default)]
    token: String,
}

#[derive(Deserialize)]
pub(super) struct NasDownloadQuery {
    #[serde(default)]
    token: String,
    name: String,
}

#[derive(Deserialize)]
pub(super) struct NasPartQuery {
    #[serde(default)]
    token: String,
    name: String,
    offset: u64,
    total: u64,
}

#[derive(Deserialize)]
pub(super) struct NasCompleteBody {
    name: String,
    total: u64,
}

fn authorize_pass(
    svc: &ControlService,
    pass_id: &str,
    headers: &HeaderMap,
    query_token: &str,
) -> Result<GuestPassSessionClaims, ApiErr> {
    let tok = extract_bearer_or_query(headers, query_token);
    if tok.is_empty() {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Pass session token required"));
    }
    svc.passes
        .verify_session(&tok, |_| true)
        .and_then(|claims| {
            if claims.pass_id == pass_id {
                Ok(claims)
            } else {
                Err("Session token belongs to a different pass".into())
            }
        })
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))
}

fn sanitize_filename(raw: &str) -> Result<String, ApiErr> {
    let base = std::path::Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if base.is_empty()
        || base == "."
        || base == ".."
        || base.contains('/')
        || base.contains('\\')
        || base.starts_with(".klyro_part_")
    {
        return Err(api_err(StatusCode::BAD_REQUEST, "Invalid filename"));
    }
    Ok(base.chars().take(180).collect())
}

pub(super) async fn http_pass_games_list(
    State(svc): State<ControlService>,
    Path(pass_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<PassTokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::GameServer {
        server_id,
        allow_wake,
    } = claims.scope
    else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a Game Server pass"));
    };

    let recs: Vec<_> = load_registry(&svc.data_dir)
        .into_iter()
        .filter(|g| server_id == "*" || g.id == server_id)
        .collect();
    let mut out = Vec::with_capacity(recs.len());
    for rec in recs {
        let state = probe_server_state(&rec.id);
        let primary_port = rec.ports.first().map(|p| p.port);
        let a2s = if state == "running"
            && let Some(qp) = rec.ports.iter().find(|p| p.is_query).map(|p| p.port)
        {
            tokio::time::timeout(Duration::from_millis(450), query_a2s_info(qp))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let art = steam_artwork(rec.game_appid);
        out.push(serde_json::json!({
            "id": rec.id,
            "name": rec.name,
            "game_name": rec.game_name,
            "state": state,
            "primary_port": primary_port,
            "players": a2s.as_ref().map(|a| a.players),
            "max_players": a2s.as_ref().map(|a| a.max_players),
            "map": a2s.map(|a| a.map).unwrap_or_default(),
            "artwork_url": art.header_url,
            "allow_wake": allow_wake,
        }));
    }
    Ok(Json(serde_json::json!({ "games": out, "allow_wake": allow_wake })))
}

pub(super) async fn http_pass_game_wake(
    State(svc): State<ControlService>,
    Path((pass_id, req_server_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<PassTokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::GameServer {
        server_id,
        allow_wake,
    } = claims.scope
    else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a Game Server pass"));
    };
    if !allow_wake || (server_id != "*" && server_id != req_server_id) {
        return Err(api_err(StatusCode::FORBIDDEN, "Starting this server is not permitted"));
    }
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|g| g.id == req_server_id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Game server not found"))?;
    let (message, task_id) = control_game_server(&svc.data_dir, &svc.tasks, &rec, "start")
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": message, "task_id": task_id })))
}

pub(super) async fn http_nas_pass_list(
    State(svc): State<ControlService>,
    Path(pass_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<PassTokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::NasFolder {
        path,
        allow_upload,
        max_file_bytes,
    } = claims.scope
    else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a File Folder pass"));
    };
    let dir = PathBuf::from(&path);
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for ent in entries.flatten() {
            let Ok(meta) = ent.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with(".klyro_part_") {
                continue;
            }
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            files.push(serde_json::json!({
                "name": name,
                "size_bytes": meta.len(),
                "modified_ms": modified_ms,
            }));
        }
    }
    files.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(serde_json::json!({
        "files": files,
        "allow_upload": allow_upload,
        "max_file_bytes": max_file_bytes,
    })))
}

pub(super) async fn http_nas_pass_download(
    State(svc): State<ControlService>,
    Path(pass_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<NasDownloadQuery>,
) -> Result<Response, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::NasFolder { path, .. } = claims.scope else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a File Folder pass"));
    };
    let clean_name = sanitize_filename(&q.name)?;
    let root = PathBuf::from(&path);
    let (file_path, _) = resolve_safe_path(&root, &clean_name, MissingPathPolicy::RequireExists)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    if !file_path.is_file() {
        return Err(api_err(StatusCode::NOT_FOUND, "File not found"));
    }
    let (body, len) = stream_file_body(&file_path)
        .await
        .map_err(|_| api_err(StatusCode::NOT_FOUND, "File unreadable"))?;
    let mut resp = Response::new(body);
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Some(sz) = len
        && let Ok(hv) = HeaderValue::from_str(&sz.to_string())
    {
        resp.headers_mut().insert(CONTENT_LENGTH, hv);
    }
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{clean_name}\"")) {
        resp.headers_mut().insert(CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
}

pub(super) async fn http_nas_pass_part(
    State(svc): State<ControlService>,
    Path(pass_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<NasPartQuery>,
    body: Body,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::NasFolder {
        path,
        allow_upload,
        max_file_bytes,
    } = claims.scope
    else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a File Folder pass"));
    };
    if !allow_upload {
        return Err(api_err(StatusCode::FORBIDDEN, "Uploads disabled on this pass"));
    }
    if q.total == 0 || q.total > max_file_bytes || q.offset >= q.total {
        return Err(api_err(StatusCode::PAYLOAD_TOO_LARGE, "File size outside pass limit"));
    }
    let clean_name = sanitize_filename(&q.name)?;
    let root = PathBuf::from(&path);
    std::fs::create_dir_all(&root)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("folder create failed: {e}")))?;
    let part_file_name = format!(".klyro_part_{clean_name}");
    let (part_path, _) = resolve_safe_path(&root, &part_file_name, MissingPathPolicy::AllowMissingAncestors)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;

    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&part_path)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("open part failed: {e}")))?;
    if file.metadata().map(|m| m.len()).unwrap_or(0) != q.total {
        file.set_len(q.total)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("allocate failed: {e}")))?;
    }
    let declared_len = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let shared = std::sync::Arc::new(file);
    let mut stream = body.into_data_stream();
    let mut written: u64 = 0;
    let mut buf: Vec<u8> = Vec::with_capacity(2 * 1024 * 1024);

    while let Some(res) = stream.next().await {
        let chunk = res.map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("stream error: {e}")))?;
        if chunk.is_empty() {
            continue;
        }
        if q.offset.saturating_add(written).saturating_add(chunk.len() as u64) > q.total {
            return Err(api_err(StatusCode::PAYLOAD_TOO_LARGE, "Chunk exceeds declared file size"));
        }
        buf.extend_from_slice(&chunk);
        if buf.len() >= 2 * 1024 * 1024 {
            let block = std::mem::replace(&mut buf, Vec::with_capacity(2 * 1024 * 1024));
            let pos = q.offset + written;
            written += block.len() as u64;
            let f = shared.clone();
            tokio::task::spawn_blocking(move || f.write_all_at(&block, pos))
                .await
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
    }
    if !buf.is_empty() {
        let pos = q.offset + written;
        written += buf.len() as u64;
        let f = shared.clone();
        tokio::task::spawn_blocking(move || f.write_all_at(&buf, pos))
            .await
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    if written == 0 || declared_len.is_some_and(|exp| written != exp) {
        return Err(api_err(StatusCode::BAD_REQUEST, "Incomplete upload chunk"));
    }
    Ok(Json(serde_json::json!({ "ok": true, "bytes": written })))
}

pub(super) async fn http_nas_pass_complete(
    State(svc): State<ControlService>,
    Path(pass_id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<PassTokenQuery>,
    Json(body): Json<NasCompleteBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let claims = authorize_pass(&svc, &pass_id, &headers, &q.token)?;
    let PassScope::NasFolder {
        path,
        allow_upload,
        max_file_bytes,
    } = claims.scope
    else {
        return Err(api_err(StatusCode::FORBIDDEN, "Not a File Folder pass"));
    };
    if !allow_upload || body.total == 0 || body.total > max_file_bytes {
        return Err(api_err(StatusCode::FORBIDDEN, "Upload not permitted"));
    }
    let clean_name = sanitize_filename(&body.name)?;
    let root = PathBuf::from(&path);
    let (part_path, _) = resolve_safe_path(
        &root,
        &format!(".klyro_part_{clean_name}"),
        MissingPathPolicy::RequireExists,
    )
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let (dest_path, _) = resolve_safe_path(&root, &clean_name, MissingPathPolicy::AllowMissingAncestors)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let actual_len = std::fs::metadata(&part_path)
        .map(|m| m.len())
        .map_err(|_| api_err(StatusCode::NOT_FOUND, "Pending upload missing"))?;
    if actual_len != body.total {
        return Err(api_err(StatusCode::CONFLICT, "Upload incomplete"));
    }
    std::fs::rename(&part_path, &dest_path)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("finalize failed: {e}")))?;
    Ok(Json(serde_json::json!({ "ok": true, "name": clean_name, "size_bytes": actual_len })))
}
