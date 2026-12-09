use super::party::{TokenQuery, extract_bearer_or_query};
use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::party::MAX_PARALLEL_PART_BYTES;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::CONTENT_LENGTH;
use axum::http::{HeaderMap, StatusCode};
use futures_util::StreamExt;
use serde::Deserialize;
use std::os::unix::fs::FileExt;

const WRITE_FLUSH_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct PartQuery {
    #[serde(default)]
    pub(super) token: String,
    pub(super) offset: u64,
}

fn spawn_write_chunk(
    file: std::sync::Arc<std::fs::File>,
    buf: Vec<u8>,
    write_pos: u64,
) -> tokio::task::JoinHandle<std::io::Result<()>> {
    tokio::task::spawn_blocking(move || file.write_all_at(&buf, write_pos))
}

async fn await_write(handle: tokio::task::JoinHandle<std::io::Result<()>>) -> Result<(), ApiErr> {
    handle
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("write task failed: {e}")))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("disk write failed: {e}")))
}

pub(super) async fn http_init_parallel_upload(
    State(svc): State<ControlService>,
    Path((lobby_id, upload_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let token = extract_bearer_or_query(&headers, &q.token);
    let init = svc
        .party
        .init_parallel_upload(&lobby_id, &upload_id, &token)
        .map_err(|(st, msg)| api_err(st, msg))?;
    Ok(Json(serde_json::json!(init)))
}

pub(super) async fn http_put_upload_part(
    State(svc): State<ControlService>,
    Path((lobby_id, upload_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<PartQuery>,
    body: Body,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let token = extract_bearer_or_query(&headers, &q.token);
    let declared_len = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let (file, approved_bytes) = svc
        .party
        .parallel_part_target(&lobby_id, &upload_id, &token, q.offset, declared_len)
        .map_err(|(st, msg)| api_err(st, msg))?;

    let mut stream = body.into_data_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(WRITE_FLUSH_BYTES);
    let mut pending: Option<tokio::task::JoinHandle<std::io::Result<()>>> = None;
    let mut part_written: u64 = 0;

    while let Some(res) = stream.next().await {
        let chunk = res.map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("upload stream error: {e}")))?;
        if chunk.is_empty() {
            continue;
        }
        let chunk_len = chunk.len() as u64;
        if q.offset.saturating_add(part_written).saturating_add(chunk_len) > approved_bytes {
            return Err(api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Upload exceeded approved size limit",
            ));
        }
        if part_written.saturating_add(chunk_len) > MAX_PARALLEL_PART_BYTES + 1024 * 1024 {
            return Err(api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Part exceeded max chunk size",
            ));
        }

        buf.extend_from_slice(&chunk);
        if buf.len() >= WRITE_FLUSH_BYTES {
            if let Some(h) = pending.take() {
                await_write(h).await?;
            }
            let write_buf = std::mem::replace(&mut buf, Vec::with_capacity(WRITE_FLUSH_BYTES));
            let write_len = write_buf.len() as u64;
            let write_pos = q.offset + part_written;
            part_written += write_len;
            pending = Some(spawn_write_chunk(file.clone(), write_buf, write_pos));
        }
    }

    if let Some(h) = pending.take() {
        await_write(h).await?;
    }
    if !buf.is_empty() {
        let write_len = buf.len() as u64;
        let write_pos = q.offset + part_written;
        part_written += write_len;
        await_write(spawn_write_chunk(file, buf, write_pos)).await?;
    }

    if part_written == 0 {
        return Err(api_err(StatusCode::BAD_REQUEST, "Empty part upload"));
    }
    if let Some(expected) = declared_len
        && part_written != expected
    {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!("Truncated part ({part_written} of {expected} bytes)"),
        ));
    }

    let received = svc
        .party
        .record_parallel_part(&lobby_id, &upload_id, q.offset, part_written);
    Ok(Json(serde_json::json!({
        "ok": true,
        "offset": q.offset,
        "bytes": part_written,
        "received_bytes": received,
    })))
}

pub(super) async fn http_complete_parallel_upload(
    State(svc): State<ControlService>,
    Path((lobby_id, upload_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let token = extract_bearer_or_query(&headers, &q.token);
    let item = svc
        .party
        .complete_parallel_upload(&lobby_id, &upload_id, &token)
        .map_err(|(st, msg)| api_err(st, msg))?;
    Ok(Json(serde_json::json!({ "ok": true, "media": item })))
}

pub(super) async fn http_abort_parallel_upload(
    State(svc): State<ControlService>,
    Path((lobby_id, upload_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let token = extract_bearer_or_query(&headers, &q.token);
    svc.party
        .abort_parallel_upload(&lobby_id, &upload_id, &token)
        .map_err(|(st, msg)| api_err(st, msg))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
