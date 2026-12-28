use super::{ApiErr, RequireAdmin, api_err};
use crate::service::ControlService;
use crate::system::wallboard::{
    WallboardConfig, collect_wallboard_snapshot, get_hydrated_wallboard_config,
    rotate_wallboard_key, save_wallboard_config, verify_wallboard_key,
};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct WallboardKeyQuery {
    #[serde(default)]
    key: String,
}

#[derive(Deserialize)]
struct WallboardPartySessionBody {
    lobby_id: String,
}

pub(crate) fn wallboard_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/wallboard/config", get(http_get_config).put(http_update_config))
        .route("/v1/wallboard/rotate-key", post(http_rotate_key))
        .route("/v1/wallboard/snapshot", get(http_get_snapshot))
        .route("/v1/wallboard/ws", get(http_wallboard_ws))
        .route("/v1/wallboard/party-session", post(http_wallboard_party_session))
}

fn authorize_wallboard_access(
    svc: &ControlService,
    headers: &HeaderMap,
    key: &str,
) -> Result<(), ApiErr> {
    if !key.trim().is_empty() && verify_wallboard_key(&svc.data_dir, &svc.passes, key) {
        return Ok(());
    }
    if super::authorize_permission(
        svc,
        headers,
        "observatory:read",
        klyro_rbac::ResourceKind::Any,
        None,
        false,
    )
    .is_ok()
    {
        return Ok(());
    }
    Err(api_err(
        StatusCode::UNAUTHORIZED,
        "Valid TV display key or Klyro sign-in required",
    ))
}

async fn http_get_config(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Json<WallboardConfig> {
    Json(get_hydrated_wallboard_config(&svc.data_dir, &svc.passes))
}

async fn http_update_config(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(body): Json<WallboardConfig>,
) -> Result<Json<WallboardConfig>, ApiErr> {
    save_wallboard_config(&svc.data_dir, &svc.passes, body)
        .map(Json)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))
}

async fn http_rotate_key(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Result<Json<WallboardConfig>, ApiErr> {
    rotate_wallboard_key(&svc.data_dir, &svc.passes)
        .map(Json)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn http_get_snapshot(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<WallboardKeyQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_wallboard_access(&svc, &headers, &q.key)?;
    let snap = collect_wallboard_snapshot(&svc).await;
    Ok(Json(serde_json::to_value(snap).unwrap_or_default()))
}

async fn http_wallboard_ws(
    ws: WebSocketUpgrade,
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<WallboardKeyQuery>,
) -> Result<Response, ApiErr> {
    authorize_wallboard_access(&svc, &headers, &q.key)?;
    Ok(ws.on_upgrade(move |socket| handle_wallboard_ws(socket, svc)))
}

async fn handle_wallboard_ws(socket: WebSocket, svc: ControlService) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let initial = collect_wallboard_snapshot(&svc).await;
    if let Ok(txt) = serde_json::to_string(&serde_json::json!({
        "op": "snapshot",
        "snapshot": initial,
    })) && ws_tx.send(WsMessage::Text(txt.into())).await.is_err()
    {
        return;
    }

    let mut tick = tokio::time::interval(Duration::from_millis(2500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tick.tick() => {
                let snap = collect_wallboard_snapshot(&svc).await;
                if let Ok(txt) = serde_json::to_string(&serde_json::json!({
                    "op": "snapshot",
                    "snapshot": snap,
                })) && ws_tx.send(WsMessage::Text(txt.into())).await.is_err() {
                    break;
                }
            }
            frame = ws_rx.next() => {
                match frame {
                    Some(Ok(WsMessage::Ping(p))) => {
                        let _ = ws_tx.send(WsMessage::Pong(p)).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }
}

async fn http_wallboard_party_session(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<WallboardKeyQuery>,
    Json(body): Json<WallboardPartySessionBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    authorize_wallboard_access(&svc, &headers, &q.key)?;
    let (session_token, me) = svc
        .party
        .issue_tv_receiver_session(&body.lobby_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let snapshot = svc
        .party
        .get_admin_snapshot(&body.lobby_id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({
        "session_token": session_token,
        "me": me,
        "snapshot": snapshot,
    })))
}
