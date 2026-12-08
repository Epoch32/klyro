use super::workloads::{HttpWorkload, LogsQuery, StartBody, StopBody, to_http_workload};
use super::{ApiErr, api_err, sse_no_buffer_headers};
use crate::service::{ControlService, WorkloadOpErr};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode};
use axum::response::IntoResponse;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::Json;
use futures_util::StreamExt;
use std::convert::Infallible;
use std::io::SeekFrom;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub(crate) async fn http_workload_logs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let logs = svc
        .workloads
        .tail_logs(&id, q.tail)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "id": id, "logs": logs })))
}

fn map_op_err(err: WorkloadOpErr) -> ApiErr {
    match err {
        WorkloadOpErr::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        WorkloadOpErr::Failed(m) => api_err(StatusCode::PRECONDITION_FAILED, m),
    }
}

pub(crate) async fn http_start_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    body: Option<Json<StartBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    let dry_run = body.map(|b| b.dry_run).unwrap_or(false);
    let summary = svc.start_workload_op(&id, dry_run).await.map_err(map_op_err)?;
    Ok(Json(to_http_workload(summary)))
}

pub(crate) async fn http_stop_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    body: Option<Json<StopBody>>,
) -> Result<Json<HttpWorkload>, ApiErr> {
    let force = body.map(|b| b.force).unwrap_or(false);
    let summary = svc.stop_workload_op(&id, force).await.map_err(map_op_err)?;
    Ok(Json(to_http_workload(summary)))
}

pub(crate) async fn http_restart_workload(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<HttpWorkload>, ApiErr> {
    let summary = svc.restart_workload_op(&id).await.map_err(map_op_err)?;
    Ok(Json(to_http_workload(summary)))
}


async fn read_log_delta(path: &std::path::Path, offset: &mut u64) -> Option<String> {
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let len = file.metadata().await.ok()?.len();
    if len < *offset {
        *offset = 0;
    }
    if len == *offset {
        return None;
    }
    file.seek(SeekFrom::Start(*offset)).await.ok()?;
    let mut buf = Vec::with_capacity((len - *offset).min(256 * 1024) as usize);
    file.read_to_end(&mut buf).await.ok()?;
    if buf.is_empty() {
        return None;
    }
    *offset += buf.len() as u64;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) async fn http_workload_logs_stream(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireViewer,
) -> Result<impl IntoResponse, ApiErr> {
    if !svc.raft.state().workloads.contains_key(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")));
    }
    let log_path = svc.workloads.logs_dir().join(format!("{id}.log"));
    let console_path = svc.data_dir.join("run").join("vmm").join(format!("{id}.console.log"));
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    tokio::spawn(async move {
        let mut last_log_len = 0u64;
        let mut last_con_len = 0u64;
        for _ in 0..3600 {
            if tx.is_closed() {
                break;
            }
            if let Some(delta) = read_log_delta(&log_path, &mut last_log_len).await
                && tx.send(delta).await.is_err()
            {
                break;
            }
            if let Some(delta) = read_log_delta(&console_path, &mut last_con_len).await
                && tx.send(delta).await.is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    });
    let stream = tokio_stream::wrappers::ReceiverStream::new(rx).map(|chunk| {
        let payload = serde_json::json!({ "chunk": chunk }).to_string();
        Ok::<SseEvent, Infallible>(SseEvent::default().event("log").data(payload))
    });
    let sse = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

