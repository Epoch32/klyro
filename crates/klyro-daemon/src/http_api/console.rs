use super::{ApiErr, api_err, sse_no_buffer_headers};
use crate::service::ControlService;
use crate::system::{ConsoleEvent, CreateConsoleRequest};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::Json;
use futures_util::SinkExt;
use futures_util::stream::{self, StreamExt};
use klyro_core::manifest::Workload;
use serde::Deserialize;
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;

#[derive(Deserialize)]
pub(crate) struct ConsoleInputBody {
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
}

pub(crate) async fn http_list_console_sessions(
    State(svc): State<ControlService>,
    _auth: super::RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
    Ok(Json(serde_json::json!({ "sessions": svc.console.list() })))
}

#[derive(Deserialize, Default)]
pub(crate) struct ConsoleStreamQuery {
    #[serde(default)]
    replay: Option<String>,
}

pub(crate) async fn http_create_console_session(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateConsoleRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let target = body.target.trim().to_string();
    let workload_kind = if let Some(wid) = target.strip_prefix("workload:") {
        super::authorize_permission(
            &svc,
            &headers,
            "workloads:console",
            klyro_rbac::ResourceKind::Workload,
            Some(wid),
            true,
        )?;
        let state = svc.raft.state();
        let wk = state
            .workloads
            .get(wid)
            .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{wid}' not found")))?;
        Some(match wk {
            Workload::Vm(_) => "vm",
            Workload::Lxc(_) => "lxc",
            Workload::Oci(_) => "oci",
        })
    } else {
        super::authorize_permission(
            &svc,
            &headers,
            "host:manage",
            klyro_rbac::ResourceKind::Host,
            None,
            true,
        )?;
        None
    };

    let vmm_run_dir = svc.data_dir.join("run").join("vmm");
    let info = svc
        .console
        .create_session_in(&target, workload_kind, Some(&vmm_run_dir), body.cols, body.rows)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let scrollback = svc
        .console
        .subscribe(&info.id)
        .map(|(sb, _)| sb)
        .unwrap_or_default();
    svc.tasks.record_instant(
        "console.open",
        format!("Opened terminal ({})", info.target),
        &info.id,
        true,
        format!("Spawned {}", info.command),
    );
    Ok(Json(serde_json::json!({
        "session": info,
        "scrollback": scrollback,
    })))
}

pub(crate) async fn http_console_stream(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<ConsoleStreamQuery>,
    _auth: super::RequireOperator,
) -> Result<impl IntoResponse, ApiErr> {
    let (scrollback, rx) = svc
        .console
        .subscribe(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("console session '{id}' not found")))?;

    let should_replay = !matches!(
        q.replay.as_deref().map(str::trim),
        Some("0" | "false" | "FALSE" | "no")
    );
    let init = if !should_replay || scrollback.is_empty() {
        Vec::new()
    } else {
        vec![Ok::<SseEvent, Infallible>(
            SseEvent::default().event("output").data(
                serde_json::to_string(&ConsoleEvent::Output { data: scrollback })
                    .unwrap_or_default(),
            ),
        )]
    };

    let live = BroadcastStream::new(rx).filter_map(|msg| async move {
        let Ok(ev) = msg else { return None };
        let ev_name = match &ev {
            ConsoleEvent::Output { .. } => "output",
            ConsoleEvent::Exit { .. } => "exit",
        };
        let payload = serde_json::to_string(&ev).ok()?;
        Some(Ok::<SseEvent, Infallible>(
            SseEvent::default().event(ev_name).data(payload),
        ))
    });

    let sse = Sse::new(stream::iter(init).chain(live))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)).text("ping"));
    Ok((sse_no_buffer_headers(), sse))
}

pub(crate) async fn http_console_ws(
    ws: WebSocketUpgrade,
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<ConsoleStreamQuery>,
    _auth: super::RequireOperator,
) -> Result<Response, ApiErr> {
    let (scrollback, rx) = svc
        .console
        .subscribe(&id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("console session '{id}' not found")))?;
    let should_replay = !matches!(
        q.replay.as_deref().map(str::trim),
        Some("0" | "false" | "FALSE" | "no")
    );
    let console = svc.console.clone();
    Ok(ws.on_upgrade(move |socket| {
        handle_console_ws(socket, console, id, should_replay, scrollback, rx)
    }))
}

async fn handle_console_ws(
    socket: WebSocket,
    console: crate::system::ConsoleManager,
    id: String,
    should_replay: bool,
    scrollback: String,
    mut rx: tokio::sync::broadcast::Receiver<ConsoleEvent>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    if should_replay && !scrollback.is_empty() && ws_tx.send(WsMessage::Text(scrollback.into())).await.is_err() {
        return;
    }

    let mut out_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ConsoleEvent::Output { data }) => {
                    if ws_tx.send(WsMessage::Text(data.into())).await.is_err() {
                        break;
                    }
                }
                Ok(ConsoleEvent::Exit { code }) => {
                    let _ = ws_tx
                        .send(WsMessage::Text(
                            format!("\r\n\x1b[38;2;232;196;158m[process exited with code {code}]\x1b[0m\r\n").into(),
                        ))
                        .await;
                    let _ = ws_tx.send(WsMessage::Close(None)).await;
                    break;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut in_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                WsMessage::Text(txt) => {
                    let s = txt.as_str();
                    if let Some(dim) = s.strip_prefix("\x00RESIZE:") {
                        if let Some((c, r)) = dim.split_once(',')
                            && let (Ok(cols), Ok(rows)) = (c.parse::<u16>(), r.parse::<u16>())
                        {
                            let _ = console.resize(&id, cols, rows);
                        }
                    } else if s == "\x00PING" {
                        // keepalive frame
                    } else if console.write_input(&id, s).is_err() {
                        break;
                    }
                }
                WsMessage::Binary(bytes) => {
                    let s = String::from_utf8_lossy(&bytes);
                    if console.write_input(&id, &s).is_err() {
                        break;
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut out_task => in_task.abort(),
        _ = &mut in_task => out_task.abort(),
    }
}

pub(crate) async fn http_console_input(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
    Json(body): Json<ConsoleInputBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if let (Some(cols), Some(rows)) = (body.cols, body.rows) {
        svc.console
            .resize(&id, cols, rows)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    }
    if let Some(data) = body.data {
        svc.console
            .write_input(&id, &data)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub(crate) async fn http_close_console_session(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: super::RequireOperator,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let closed = svc.console.close(&id);
    Ok(Json(serde_json::json!({ "closed": closed })))
}

