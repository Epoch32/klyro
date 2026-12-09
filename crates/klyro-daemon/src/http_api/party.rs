use super::{ApiErr, RequireAdmin, api_err};
use crate::service::ControlService;
use crate::system::now_unix_ms;
use crate::system::party::protocol::{ClientWsMsg, GuestSessionClaims, PartyGlobalConfig, ServerWsMsg};
use crate::system::party::{CreateLobbyRequest, UpdateLobbyRequest};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;

#[derive(Deserialize)]
struct InviteQuery {
    #[serde(default)]
    invite: String,
}

#[derive(Deserialize)]
pub(super) struct TokenQuery {
    #[serde(default)]
    pub(super) token: String,
}

#[derive(Deserialize)]
struct DeleteLobbyQuery {
    #[serde(default)]
    purge: bool,
}

#[derive(Deserialize)]
struct JoinBody {
    invite: String,
    username: String,
    #[serde(default)]
    pin: Option<String>,
}

pub(crate) fn party_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/party/config", get(http_get_config).put(http_update_config))
        .route("/v1/party", get(http_list_lobbies).post(http_create_lobby))
        .route(
            "/v1/party/{id}",
            get(http_get_admin_lobby)
                .patch(http_update_lobby)
                .delete(http_delete_lobby),
        )
        .route("/v1/party/{id}/info", get(http_guest_info))
        .route("/v1/party/{id}/join", axum::routing::post(http_guest_join))
        .route("/v1/party/{id}/ws", get(http_party_ws))
        .route("/v1/party/{id}/upload/{upload_id}/ws", get(super::party_media::http_upload_ws))
        .route(
            "/v1/party/{id}/upload/{upload_id}",
            axum::routing::delete(super::party_upload::http_abort_parallel_upload),
        )
        .route(
            "/v1/party/{id}/upload/{upload_id}/init",
            axum::routing::post(super::party_upload::http_init_parallel_upload),
        )
        .route(
            "/v1/party/{id}/upload/{upload_id}/part",
            axum::routing::put(super::party_upload::http_put_upload_part),
        )
        .route(
            "/v1/party/{id}/upload/{upload_id}/complete",
            axum::routing::post(super::party_upload::http_complete_parallel_upload),
        )
        .route("/v1/party/{id}/media/{media_id}", get(super::party_media::http_stream_media))
        .route(
            "/v1/party/{id}/media/{media_id}/sub/{sub_idx}",
            get(super::party_media::http_get_subtitle),
        )
}

pub(super) fn extract_bearer_or_query(headers: &HeaderMap, query_token: &str) -> String {
    if !query_token.trim().is_empty() {
        return query_token.trim().to_string();
    }
    headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

pub(super) fn authorize_lobby_access(
    svc: &ControlService,
    lobby_id: &str,
    headers: &HeaderMap,
    query_token: &str,
) -> Result<GuestSessionClaims, ApiErr> {
    let token = extract_bearer_or_query(headers, query_token);
    if !token.is_empty() {
        return svc
            .party
            .verify_session(lobby_id, &token)
            .map_err(|e| api_err(StatusCode::FORBIDDEN, e));
    }
    if let Ok(admin) = svc.auth.authorize(headers, klyro_auth::Role::Admin) {
        let (_, claims) = svc
            .party
            .issue_admin_session(lobby_id, &admin.username)
            .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
        return Ok(claims);
    }
    Err(api_err(StatusCode::UNAUTHORIZED, "Lobby session token required"))
}

async fn http_get_config(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Json<PartyGlobalConfig> {
    Json(svc.party.get_config())
}

async fn http_update_config(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(body): Json<PartyGlobalConfig>,
) -> Result<Json<PartyGlobalConfig>, ApiErr> {
    svc.party
        .update_config(body)
        .map(Json)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))
}

async fn http_list_lobbies(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "lobbies": svc.party.list_lobbies(),
        "config": svc.party.get_config(),
    }))
}

async fn http_create_lobby(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(body): Json<CreateLobbyRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let lobby = svc
        .party
        .create_lobby(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "lobby": lobby })))
}

async fn http_get_admin_lobby(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    auth: super::AuthUser,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if auth.0.role != klyro_auth::Role::Admin {
        return Err(api_err(StatusCode::FORBIDDEN, "Admin role required"));
    }
    let snapshot = svc
        .party
        .get_admin_snapshot(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let (session_token, claims) = svc
        .party
        .issue_admin_session(&id, &auth.0.username)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    let summary = svc.party.list_lobbies().into_iter().find(|l| l.id == id);
    Ok(Json(serde_json::json!({
        "snapshot": snapshot,
        "session_token": session_token,
        "me": claims,
        "invite_secret": summary.map(|s| s.invite_secret).unwrap_or_default(),
    })))
}

async fn http_update_lobby(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
    Json(body): Json<UpdateLobbyRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let snapshot = svc
        .party
        .update_lobby(&id, body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "snapshot": snapshot })))
}

async fn http_delete_lobby(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DeleteLobbyQuery>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.party
        .close_and_delete_lobby(&id, q.purge)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_guest_info(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<InviteQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let info = svc
        .party
        .get_guest_info(&id, &q.invite)
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;
    Ok(Json(info))
}

async fn http_guest_join(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Json(body): Json<JoinBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let (session_token, claims) = svc
        .party
        .join_guest(&id, &body.invite, &body.username, body.pin.as_deref())
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;
    let snapshot = svc
        .party
        .get_admin_snapshot(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({
        "session_token": session_token,
        "me": claims,
        "snapshot": snapshot,
    })))
}

async fn http_party_ws(
    ws: WebSocketUpgrade,
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiErr> {
    let claims = authorize_lobby_access(&svc, &id, &headers, &q.token)?;
    Ok(ws.on_upgrade(move |socket| handle_party_ws(socket, svc, claims)))
}

fn should_deliver_to_client(msg: &ServerWsMsg, pid: &str) -> bool {
    match msg {
        ServerWsMsg::UploadAuthorized { target_participant_id, .. }
        | ServerWsMsg::UploadPendingApproval { target_participant_id, .. }
        | ServerWsMsg::UploadRejected { target_participant_id, .. }
        | ServerWsMsg::UploadInvited { target_participant_id, .. }
        | ServerWsMsg::Kicked { target_participant_id, .. } => target_participant_id == pid,
        ServerWsMsg::Error { target_participant_id: Some(t), .. } => t == pid,
        _ => true,
    }
}

async fn handle_party_ws(socket: WebSocket, svc: ControlService, claims: GuestSessionClaims) {
    let Ok((mut rx, initial)) = svc.party.subscribe_ws(&claims) else {
        return;
    };
    let (mut ws_tx, mut ws_rx) = socket.split();
    if let Ok(init_json) = serde_json::to_string(&ServerWsMsg::State { snapshot: initial }) {
        let _ = ws_tx.send(WsMessage::Text(init_json.into())).await;
    }

    let (pong_tx, mut pong_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let svc_in = svc.clone();
    let claims_in = claims.clone();
    let reader = tokio::spawn(async move {
        while let Some(Ok(frame)) = ws_rx.next().await {
            match frame {
                WsMessage::Text(txt) => {
                    if let Ok(parsed) = serde_json::from_str::<ClientWsMsg>(&txt) {
                        if let ClientWsMsg::Ping { client_tx_ms, seq } = parsed {
                            let server_rx_ms = now_unix_ms();
                            let pong = serde_json::json!({
                                "op": "pong",
                                "client_tx_ms": client_tx_ms,
                                "server_rx_ms": server_rx_ms,
                                "server_tx_ms": now_unix_ms(),
                                "seq": seq,
                            });
                            if let Ok(s) = serde_json::to_string(&pong) {
                                let _ = pong_tx.send(s);
                            }
                        } else {
                            svc_in.party.handle_client_msg(&claims_in, parsed);
                        }
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
    });

    let pid = claims.participant_id.clone();
    loop {
        tokio::select! {
            Some(pong) = pong_rx.recv() => {
                if ws_tx.send(WsMessage::Text(pong.into())).await.is_err() {
                    break;
                }
            }
            res = rx.recv() => {
                match res {
                    Ok(ev) => {
                        if !should_deliver_to_client(&ev, &pid) {
                            continue;
                        }
                        let should_close = matches!(ev, ServerWsMsg::Kicked { .. } | ServerWsMsg::Closed { .. });
                        if let Ok(txt) = serde_json::to_string(&ev)
                            && ws_tx.send(WsMessage::Text(txt.into())).await.is_err()
                        {
                            break;
                        }
                        if should_close {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }

    reader.abort();
    svc.party.disconnect_ws(&claims);
}

