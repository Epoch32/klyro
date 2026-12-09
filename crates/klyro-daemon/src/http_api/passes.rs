use super::passes_portal::{
    http_nas_pass_complete, http_nas_pass_download, http_nas_pass_list, http_nas_pass_part,
    http_pass_games_list, http_pass_game_wake,
};
use super::{ApiErr, RequireAdmin, api_err};
use crate::service::ControlService;
use crate::system::games::load_registry;
use crate::system::nas::shares::load_shares;
use crate::system::probe_storage_pools;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use klyro_auth::{
    CreateGuestPassRequest, PassScope, UpdateGuestPassRequest, passes::generate_pass_hex,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct KeyQuery {
    #[serde(default)]
    key: String,
}

#[derive(Deserialize)]
struct RedeemBody {
    key: String,
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

pub(crate) fn passes_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/passes", get(http_list_passes).post(http_create_pass))
        .route(
            "/v1/passes/{id}",
            axum::routing::patch(http_update_pass).delete(http_delete_pass),
        )
        .route("/v1/passes/{id}/rotate", post(http_rotate_pass))
        .route("/v1/passes/{id}/info", get(http_public_pass_info))
        .route("/v1/passes/{id}/redeem", post(http_redeem_pass))
        .route("/v1/passes/{id}/games", get(http_pass_games_list))
        .route("/v1/passes/{id}/games/{server_id}/wake", post(http_pass_game_wake))
        .route("/v1/passes/{id}/files", get(http_nas_pass_list))
        .route("/v1/passes/{id}/files/download", get(http_nas_pass_download))
        .route("/v1/passes/{id}/files/part", axum::routing::put(http_nas_pass_part))
        .route("/v1/passes/{id}/files/complete", post(http_nas_pass_complete))
}

async fn http_list_passes(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
) -> Json<serde_json::Value> {
    // Ensure Wallboard pass shows up even before /wallboard is visited.
    let _ = crate::system::wallboard::ensure_wallboard_pass(&svc.data_dir, &svc.passes);
    let passes = svc.passes.list();

    let games: Vec<_> = load_registry(&svc.data_dir)
        .into_iter()
        .map(|g| serde_json::json!({ "id": g.id, "name": g.name, "game_name": g.game_name }))
        .collect();

    let mut folder_suggestions: Vec<String> = Vec::new();
    for s in load_shares(&svc.data_dir) {
        if !s.path.trim().is_empty() && !folder_suggestions.contains(&s.path) {
            folder_suggestions.push(s.path);
        }
    }
    for p in probe_storage_pools() {
        if !p.mountpoint.trim().is_empty() && !folder_suggestions.contains(&p.mountpoint) {
            folder_suggestions.push(p.mountpoint);
        }
    }
    let drop_default = svc.data_dir.join("guest-drops").to_string_lossy().to_string();
    if !folder_suggestions.contains(&drop_default) {
        folder_suggestions.push(drop_default);
    }

    Json(serde_json::json!({
        "passes": passes,
        "games": games,
        "folder_suggestions": folder_suggestions,
    }))
}

async fn http_create_pass(
    State(svc): State<ControlService>,
    _auth: RequireAdmin,
    Json(mut body): Json<CreateGuestPassRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    if let PassScope::NasFolder {
        path,
        allow_upload,
        max_file_bytes,
    } = &mut body.scope
    {
        let trimmed = path.trim().to_string();
        if trimmed.is_empty() {
            return Err(api_err(StatusCode::BAD_REQUEST, "Folder path is required"));
        }
        if trimmed.contains("..") {
            return Err(api_err(StatusCode::BAD_REQUEST, "Folder path must not contain '..'"));
        }
        if *allow_upload {
            std::fs::create_dir_all(&trimmed)
                .map_err(|e| api_err(StatusCode::BAD_REQUEST, format!("Could not prepare folder: {e}")))?;
        }
        *path = trimmed;
        *max_file_bytes = (*max_file_bytes).max(1024 * 1024);
    }

    let pass = svc
        .passes
        .create(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "pass": pass })))
}

async fn http_update_pass(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
    Json(body): Json<UpdateGuestPassRequest>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let pass = svc
        .passes
        .update(&id, body)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "pass": pass })))
}

async fn http_rotate_pass(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let pass = svc
        .passes
        .rotate_secret(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "pass": pass })))
}

async fn http_delete_pass(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    _auth: RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.passes
        .delete(&id)
        .map_err(|e| api_err(StatusCode::NOT_FOUND, e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn http_public_pass_info(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<KeyQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let info = svc
        .passes
        .get_public_info(&id, &q.key)
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;
    Ok(Json(serde_json::to_value(info).unwrap_or_default()))
}

async fn http_redeem_pass(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Json(body): Json<RedeemBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let guest_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Guest")
        .chars()
        .take(40)
        .collect::<String>();
    let subject_id = format!("gp-{}", generate_pass_hex(5));
    let (session_token, claims) = svc
        .passes
        .redeem(&id, &body.key, body.pin.as_deref(), subject_id, guest_name)
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;
    let info = svc
        .passes
        .get_public_info(&id, &body.key)
        .map_err(|e| api_err(StatusCode::FORBIDDEN, e))?;

    let redirect_path = match &claims.scope {
        PassScope::WatchParty { lobby_id } => {
            Some(format!("/party/{lobby_id}?invite={}", body.key.trim()))
        }
        PassScope::Wallboard => Some(format!("/tv?key={}", body.key.trim())),
        _ => None,
    };

    Ok(Json(serde_json::json!({
        "session_token": session_token,
        "pass": info,
        "scope": claims.scope,
        "redirect_path": redirect_path,
    })))
}
