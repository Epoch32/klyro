use super::party::{TokenQuery, authorize_lobby_access, extract_bearer_or_query};
use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use axum::body::Body;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

async fn send_ws_json(socket: &mut WebSocket, val: &serde_json::Value) -> bool {
    let Ok(s) = serde_json::to_string(val) else {
        return false;
    };
    socket.send(WsMessage::Text(s.into())).await.is_ok()
}

pub(super) async fn http_upload_ws(
    ws: WebSocketUpgrade,
    State(svc): State<ControlService>,
    Path((lobby_id, upload_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiErr> {
    let token = extract_bearer_or_query(&headers, &q.token);
    let target = svc
        .party
        .acquire_upload_stream(&lobby_id, &upload_id, &token, None)
        .map_err(|(st, msg)| api_err(st, msg))?;
    let tmp_path = target.tmp_path;
    let lobby_dir = target.lobby_dir;
    let approved_bytes = target.approved_bytes;
    let resume_offset = target.resume_offset;
    let filename = target.filename;
    let participant_id = target.participant_id;
    let username = target.username;

    if let Err(e) = tokio::fs::create_dir_all(&lobby_dir).await {
        svc.party.release_upload_stream(&lobby_id, &upload_id, resume_offset);
        return Err(api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("create media dir failed: {e}"),
        ));
    }

    let mut file = match tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&tmp_path)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            svc.party.release_upload_stream(&lobby_id, &upload_id, resume_offset);
            return Err(api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("open upload temp file failed: {e}"),
            ));
        }
    };
    if let Err(e) = file.set_len(resume_offset).await
        && e.kind() != std::io::ErrorKind::Unsupported
    {
        svc.party.release_upload_stream(&lobby_id, &upload_id, resume_offset);
        return Err(api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("prepare resume file length failed: {e}"),
        ));
    }
    if resume_offset > 0
        && let Err(e) = file.seek(std::io::SeekFrom::Start(resume_offset)).await
    {
        svc.party.release_upload_stream(&lobby_id, &upload_id, resume_offset);
        return Err(api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("seek resume offset failed: {e}"),
        ));
    }

    Ok(ws
        .max_frame_size(16 * 1024 * 1024)
        .max_message_size(32 * 1024 * 1024)
        .on_upgrade(move |socket| {
            handle_upload_ws(
                socket,
                svc,
                file,
                lobby_id,
                upload_id,
                tmp_path,
                lobby_dir,
                approved_bytes,
                resume_offset,
                filename,
                participant_id,
                username,
            )
        }))
}

#[allow(clippy::too_many_arguments)]
async fn handle_upload_ws(
    mut socket: WebSocket,
    svc: ControlService,
    mut file: tokio::fs::File,
    lobby_id: String,
    upload_id: String,
    tmp_path: std::path::PathBuf,
    lobby_dir: std::path::PathBuf,
    approved_bytes: u64,
    resume_offset: u64,
    filename: String,
    participant_id: String,
    username: String,
) {
    let ready_msg = serde_json::json!({
        "op": "ready",
        "approved_bytes": approved_bytes,
        "resume_offset": resume_offset,
        "chunk_bytes": 4 * 1024 * 1024,
    });
    if !send_ws_json(&mut socket, &ready_msg).await {
        svc.party
            .release_upload_stream(&lobby_id, &upload_id, resume_offset);
        return;
    }

    let mut written: u64 = resume_offset;
    let mut last_tick = Instant::now();
    let mut completed = false;
    let mut cancelled = false;

    while let Some(res) = socket.recv().await {
        let Ok(msg) = res else { break };
        match msg {
            WsMessage::Binary(chunk) => {
                let next_total = written.saturating_add(chunk.len() as u64);
                if next_total > approved_bytes {
                    cancelled = true;
                    let _ = send_ws_json(
                        &mut socket,
                        &serde_json::json!({
                            "op": "error",
                            "message": "Upload exceeded approved token size limit"
                        }),
                    )
                    .await;
                    break;
                }
                if let Err(e) = file.write_all(&chunk).await {
                    let _ = send_ws_json(
                        &mut socket,
                        &serde_json::json!({
                            "op": "error",
                            "message": format!("disk write failed: {e}")
                        }),
                    )
                    .await;
                    break;
                }
                written = next_total;
                if last_tick.elapsed() >= Duration::from_millis(500) {
                    svc.party.update_upload_progress(&lobby_id, &upload_id, written);
                    last_tick = Instant::now();
                }
                if !send_ws_json(
                    &mut socket,
                    &serde_json::json!({ "op": "ack", "received_bytes": written }),
                )
                .await
                {
                    break;
                }
            }
            WsMessage::Text(txt) => {
                let op = serde_json::from_str::<serde_json::Value>(&txt)
                    .ok()
                    .and_then(|v| v.get("op")?.as_str().map(str::to_string))
                    .unwrap_or_default();
                if op == "cancel" {
                    cancelled = true;
                    break;
                }
                if op != "finish" {
                    continue;
                }
                if let Err(e) = file.flush().await {
                    let _ = send_ws_json(
                        &mut socket,
                        &serde_json::json!({ "op": "error", "message": format!("flush failed: {e}") }),
                    )
                    .await;
                    break;
                }
                if written == 0 {
                    let _ = send_ws_json(
                        &mut socket,
                        &serde_json::json!({ "op": "error", "message": "Uploaded 0 bytes" }),
                    )
                    .await;
                    break;
                }
                match svc.party.finalize_upload(
                    &lobby_id,
                    &upload_id,
                    &tmp_path,
                    &lobby_dir,
                    &filename,
                    written,
                    participant_id.clone(),
                    username.clone(),
                ) {
                    Ok(item) => {
                        completed = true;
                        let _ = send_ws_json(
                            &mut socket,
                            &serde_json::json!({ "op": "complete", "media": item }),
                        )
                        .await;
                    }
                    Err(e) => {
                        let _ = send_ws_json(
                            &mut socket,
                            &serde_json::json!({ "op": "error", "message": e }),
                        )
                        .await;
                    }
                }
                break;
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }

    if cancelled {
        svc.party.abort_upload(&lobby_id, &upload_id, &tmp_path);
    } else if !completed {
        let _ = file.flush().await;
        svc.party.release_upload_stream(&lobby_id, &upload_id, written);
    }
}

fn parse_byte_range(range_header: &str, file_size: u64) -> Option<(u64, u64)> {
    let spec = range_header.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    if a.is_empty() {
        let suffix: u64 = b.trim().parse().ok()?;
        if suffix == 0 || file_size == 0 {
            return None;
        }
        let start = file_size.saturating_sub(suffix);
        return Some((start, file_size - 1));
    }
    let start: u64 = a.trim().parse().ok()?;
    if start >= file_size {
        return None;
    }
    let end = if b.trim().is_empty() {
        file_size - 1
    } else {
        b.trim().parse::<u64>().ok()?.min(file_size - 1)
    };
    (start <= end).then_some((start, end))
}

pub(super) async fn http_stream_media(
    State(svc): State<ControlService>,
    Path((lobby_id, media_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiErr> {
    let _claims = authorize_lobby_access(&svc, &lobby_id, &headers, &q.token)?;
    let (path, mime) = svc
        .party
        .resolve_media_file(&lobby_id, &media_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;

    let mut file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| api_err(StatusCode::NOT_FOUND, "media file missing"))?;
    let total_size = file
        .metadata()
        .await
        .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "stat failed"))?
        .len();

    let (status, start, len) = if let Some(rh) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        let Some((s, e)) = parse_byte_range(rh, total_size) else {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            if let Ok(hv) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                resp.headers_mut().insert(CONTENT_RANGE, hv);
            }
            return Ok(resp);
        };
        (StatusCode::PARTIAL_CONTENT, s, e - s + 1)
    } else {
        (StatusCode::OK, 0, total_size)
    };

    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|_| api_err(StatusCode::INTERNAL_SERVER_ERROR, "seek failed"))?;
    }

    let stream = futures_util::stream::try_unfold((file, len), |(mut f, rem)| async move {
        if rem == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        let to_read = (rem as usize).min(256 * 1024);
        let mut buf = vec![0u8; to_read];
        let n = f.read(&mut buf).await?;
        if n == 0 {
            Ok(None)
        } else {
            buf.truncate(n);
            Ok(Some((axum::body::Bytes::from(buf), (f, rem - n as u64))))
        }
    });

    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    if let Ok(hv) = HeaderValue::from_str(&mime) {
        resp.headers_mut().insert(CONTENT_TYPE, hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&len.to_string()) {
        resp.headers_mut().insert(CONTENT_LENGTH, hv);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        let end = start + len - 1;
        if let Ok(hv) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}")) {
            resp.headers_mut().insert(CONTENT_RANGE, hv);
        }
    }
    Ok(resp)
}

pub(super) async fn http_get_subtitle(
    State(svc): State<ControlService>,
    Path((lobby_id, media_id, sub_idx)): Path<(String, String, usize)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiErr> {
    let _claims = authorize_lobby_access(&svc, &lobby_id, &headers, &q.token)?;
    let path = svc
        .party
        .resolve_subtitle_file(&lobby_id, &media_id, sub_idx)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| api_err(StatusCode::NOT_FOUND, "subtitle file missing"))?;
    let mut resp = Response::new(Body::from(bytes));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/vtt; charset=utf-8"),
    );
    Ok(resp)
}
