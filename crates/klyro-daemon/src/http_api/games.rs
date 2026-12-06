use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::FirewallRule;
use crate::system::games::discover::{
    detect_custom_launchers, inspect_oci_image_env, satisfactory_claim_server,
    satisfactory_is_unclaimed,
};
use crate::system::games::files::{
    list_editable_files, parse_steam_progress_from_log, read_editable_file, tail_server_logs,
    write_editable_file,
};
use crate::system::games::presets::{
    builtin_presets, find_preset, lookup_steam_app, steam_artwork,
};
use crate::system::games::runtime::{
    control_game_server, probe_server_state, query_a2s_info, spawn_pull_and_prepare,
    sync_server_files_and_unit, teardown_server,
};
use crate::system::games::{
    GameMount, GamePort, GameServerRecord, GameServerView, load_registry, save_registry,
    server_dir, validate_server_id,
};
use crate::system::host::binary_exists;
use crate::system::now_unix_ms;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use klyro_auth::Role;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(crate) struct SteamLookupQuery {
    appid: u32,
}

#[derive(Deserialize)]
pub(crate) struct CreateGameServerBody {
    id: String,
    name: String,
    preset_id: String,
    #[serde(default)]
    game_name: String,
    #[serde(default)]
    game_appid: u32,
    #[serde(default)]
    server_appid: u32,
    #[serde(default)]
    oci_image: String,
    #[serde(default)]
    cpus: u32,
    #[serde(default)]
    mem_mib: u64,
    #[serde(default)]
    ports: Option<Vec<GamePort>>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    startup_cmd: String,
    #[serde(default)]
    steam_branch: String,
    #[serde(default = "default_true")]
    autostart: bool,
    #[serde(default = "default_true")]
    auto_start_now: bool,
}

#[derive(Deserialize)]
pub(crate) struct UpdateGameServerBody {
    name: Option<String>,
    cpus: Option<u32>,
    mem_mib: Option<u64>,
    ports: Option<Vec<GamePort>>,
    env: Option<BTreeMap<String, String>>,
    startup_cmd: Option<String>,
    steam_branch: Option<String>,
    autostart: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct DeleteGameQuery {
    #[serde(default)]
    purge: bool,
}

#[derive(Deserialize)]
pub(crate) struct GameActionBody {
    action: String, // "start" | "stop" | "restart" | "update" | "open_ports"
}

#[derive(Deserialize)]
pub(crate) struct GameLogsQuery {
    #[serde(default = "default_log_lines")]
    lines: usize,
}

#[derive(Deserialize)]
pub(crate) struct GameFileQuery {
    path: String,
}

#[derive(Deserialize)]
pub(crate) struct WriteGameFileBody {
    path: String,
    content: String,
}

#[derive(Deserialize)]
pub(crate) struct SatisfactoryClaimBody {
    #[serde(default)]
    server_name: String,
    admin_password: String,
    #[serde(default)]
    client_password: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_log_lines() -> usize {
    160
}

async fn build_view(data_dir: &std::path::Path, rec: GameServerRecord, probe_a2s: bool) -> GameServerView {
    let state = probe_server_state(&rec.id);
    let primary_port = rec.ports.first().map(|p| p.port);
    let a2s = if probe_a2s && state == "running" {
        if let Some(qp) = rec.ports.iter().find(|p| p.is_query).map(|p| p.port) {
            query_a2s_info(qp).await
        } else {
            None
        }
    } else {
        None
    };
    let artwork = steam_artwork(rec.game_appid);
    let ddir = server_dir(data_dir, &rec.id).display().to_string();
    let steam_progress = if state == "running" || state == "starting" {
        parse_steam_progress_from_log(data_dir, &rec.id)
    } else {
        None
    };
    GameServerView {
        record: rec,
        state,
        artwork,
        data_dir: ddir,
        primary_port,
        a2s,
        steam_progress,
    }
}

pub(crate) async fn http_games_catalog(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    Ok(Json(serde_json::json!({
        "containerd_installed": binary_exists("ctr"),
        "presets": builtin_presets(),
    })))
}

pub(crate) async fn http_games_steam_lookup(
    State(svc): State<ControlService>,
    Query(q): Query<SteamLookupQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let info = lookup_steam_app(q.appid)
        .await
        .map_err(|e| api_err(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(serde_json::to_value(info).unwrap_or_default()))
}

pub(crate) async fn http_list_game_servers(
    State(svc): State<ControlService>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let list = load_registry(&svc.data_dir);
    let mut views = Vec::with_capacity(list.len());
    for rec in list {
        views.push(build_view(&svc.data_dir, rec, true).await);
    }
    Ok(Json(serde_json::json!({
        "containerd_installed": binary_exists("ctr"),
        "servers": views,
    })))
}

pub(crate) async fn http_create_game_server(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Json(body): Json<CreateGameServerBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let id = validate_server_id(&body.id).map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let mut list = load_registry(&svc.data_dir);
    if list.iter().any(|s| s.id == id) {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("game server '{id}' already exists"),
        ));
    }

    let (game_name, game_appid, server_appid, oci_image, runtime_badge, def_cpus, def_mem, def_ports, mounts, mut env) =
        if let Some(p) = find_preset(&body.preset_id) {
            let mut defaults = BTreeMap::new();
            for f in &p.env_fields {
                defaults.insert(f.key.clone(), f.default_value.clone());
            }
            (
                p.name,
                p.game_appid,
                p.server_appid,
                if body.oci_image.trim().is_empty() {
                    p.oci_image
                } else {
                    body.oci_image.trim().to_string()
                },
                p.runtime_badge,
                p.recommended_cpus,
                p.recommended_mem_mib,
                p.ports,
                p.mounts,
                defaults,
            )
        } else if body.preset_id == "custom" {
            if body.server_appid == 0 {
                return Err(api_err(
                    StatusCode::BAD_REQUEST,
                    "a valid Steam Server AppID is required for custom servers",
                ));
            }
            (
                if body.game_name.trim().is_empty() {
                    format!("Steam App {}", body.server_appid)
                } else {
                    body.game_name.trim().to_string()
                },
                if body.game_appid > 0 {
                    body.game_appid
                } else {
                    body.server_appid
                },
                body.server_appid,
                if body.oci_image.trim().is_empty() {
                    "docker.io/cm2network/steamcmd:root".into()
                } else {
                    body.oci_image.trim().to_string()
                },
                "SteamCMD".into(),
                2,
                4096,
                vec![GamePort {
                    port: 27015,
                    protocol: "udp".into(),
                    label: "Game & Query".into(),
                    is_query: true,
                }],
                vec![GameMount {
                    host_subdir: "data".into(),
                    container_path: "/server".into(),
                }],
                BTreeMap::new(),
            )
        } else {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                format!("unknown game preset '{}'", body.preset_id),
            ));
        };

    for (k, v) in body.env {
        env.insert(k, v);
    }

    let rec = GameServerRecord {
        id: id.clone(),
        name: if body.name.trim().is_empty() {
            id.clone()
        } else {
            body.name.trim().to_string()
        },
        preset_id: body.preset_id,
        game_name,
        game_appid,
        server_appid,
        oci_image,
        runtime_badge,
        cpus: if body.cpus > 0 { body.cpus } else { def_cpus },
        mem_mib: if body.mem_mib >= 512 {
            body.mem_mib
        } else {
            def_mem
        },
        ports: body.ports.filter(|p| !p.is_empty()).unwrap_or(def_ports),
        mounts,
        env,
        startup_cmd: body.startup_cmd,
        steam_branch: body.steam_branch,
        autostart: body.autostart,
        created_at_ms: now_unix_ms(),
    };

    list.push(rec.clone());
    save_registry(&svc.data_dir, &list).map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    let task_id = spawn_pull_and_prepare(
        svc.data_dir.clone(),
        svc.tasks.clone(),
        rec.clone(),
        body.auto_start_now,
    );
    let view = build_view(&svc.data_dir, rec, false).await;
    Ok(Json(serde_json::json!({
        "ok": true,
        "task_id": task_id,
        "server": view,
    })))
}

pub(crate) async fn http_get_game_server(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("game server '{id}' not found")))?;
    let preset = find_preset(&rec.preset_id);
    let oci_image = rec.oci_image.clone();
    let is_custom = rec.preset_id == "custom";
    let is_satis = rec.preset_id == "satisfactory";
    let satis_port = rec.ports.first().map(|p| p.port).unwrap_or(7777);
    let view = build_view(&svc.data_dir, rec, true).await;
    let files = list_editable_files(&svc.data_dir, &id);
    let discovered_env = inspect_oci_image_env(&oci_image).await;
    let detected_launchers = if is_custom {
        detect_custom_launchers(&svc.data_dir, &id)
    } else {
        Vec::new()
    };
    let satisfactory_unclaimed = if is_satis && view.state == "running" {
        satisfactory_is_unclaimed(satis_port).await
    } else {
        None
    };
    Ok(Json(serde_json::json!({
        "server": view,
        "preset": preset,
        "files": files,
        "discovered_env": discovered_env,
        "detected_launchers": detected_launchers,
        "satisfactory_unclaimed": satisfactory_unclaimed,
    })))
}

pub(crate) async fn http_update_game_server(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UpdateGameServerBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let mut list = load_registry(&svc.data_dir);
    let Some(rec) = list.iter_mut().find(|s| s.id == id) else {
        return Err(api_err(StatusCode::NOT_FOUND, format!("game server '{id}' not found")));
    };
    if let Some(n) = body.name
        && !n.trim().is_empty()
    {
        rec.name = n.trim().to_string();
    }
    if let Some(c) = body.cpus
        && c > 0
    {
        rec.cpus = c;
    }
    if let Some(m) = body.mem_mib
        && m >= 512
    {
        rec.mem_mib = m;
    }
    if let Some(p) = body.ports {
        rec.ports = p;
    }
    if let Some(env) = body.env {
        rec.env = env;
    }
    if let Some(cmd) = body.startup_cmd {
        rec.startup_cmd = cmd;
    }
    if let Some(br) = body.steam_branch {
        rec.steam_branch = br;
    }
    if let Some(auto) = body.autostart {
        rec.autostart = auto;
    }
    let updated = rec.clone();
    save_registry(&svc.data_dir, &list).map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let _ = sync_server_files_and_unit(&svc.data_dir, &updated);
    svc.tasks.notify_state_changed("games");
    let view = build_view(&svc.data_dir, updated, false).await;
    Ok(Json(serde_json::json!({ "ok": true, "server": view })))
}

pub(crate) async fn http_delete_game_server(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DeleteGameQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let mut list = load_registry(&svc.data_dir);
    let before = list.len();
    list.retain(|s| s.id != id);
    if list.len() == before {
        return Err(api_err(StatusCode::NOT_FOUND, format!("game server '{id}' not found")));
    }
    teardown_server(&svc.data_dir, &id, q.purge).await;
    save_registry(&svc.data_dir, &list).map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    svc.tasks.notify_state_changed("games");
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub(crate) async fn http_game_server_action(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<GameActionBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("game server '{id}' not found")))?;

    if body.action == "open_ports" {
        let mut added = 0usize;
        let snap = svc.firewall.snapshot();
        for p in &rec.ports {
            let port_str = p.port.to_string();
            let exists = snap.config.rules.iter().any(|r| {
                r.direction == "input"
                    && r.action == "accept"
                    && r.port == port_str
                    && (r.protocol == p.protocol || r.protocol == "both")
            });
            if !exists {
                let rule = FirewallRule {
                    id: String::new(),
                    direction: "input".into(),
                    action: "accept".into(),
                    protocol: p.protocol.clone(),
                    port: port_str,
                    source_cidr: String::new(),
                    comment: format!("Game: {} ({})", rec.name, p.label),
                    enabled: true,
                    created_at_ms: 0,
                };
                svc.firewall
                    .add_rule(&svc.tasks, rule)
                    .await
                    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                added += 1;
            }
        }
        return Ok(Json(serde_json::json!({
            "ok": true,
            "message": if added > 0 {
                format!("Opened {added} firewall port rule(s) for {}", rec.name)
            } else {
                format!("All ports for {} are already open in firewall", rec.name)
            },
        })));
    }

    let (message, task_id) = control_game_server(&svc.data_dir, &svc.tasks, &rec, &body.action)
        .await
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": message,
        "task_id": task_id,
    })))
}

pub(crate) async fn http_game_server_logs(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<GameLogsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Viewer)?;
    let state = probe_server_state(&id);
    let steam_progress = if state == "running" || state == "starting" {
        parse_steam_progress_from_log(&svc.data_dir, &id)
    } else {
        None
    };
    Ok(Json(serde_json::json!({
        "state": state,
        "logs": tail_server_logs(&svc.data_dir, &id, q.lines),
        "steam_progress": steam_progress,
    })))
}

pub(crate) async fn http_read_game_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<GameFileQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let content = read_editable_file(&svc.data_dir, &id, &q.path)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "path": q.path, "content": content })))
}

pub(crate) async fn http_write_game_file(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<WriteGameFileBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    write_editable_file(&svc.data_dir, &id, &body.path, &body.content)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "path": body.path })))
}

pub(crate) async fn http_satisfactory_claim(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SatisfactoryClaimBody>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let rec = load_registry(&svc.data_dir)
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("game server '{id}' not found")))?;
    let port = rec.ports.first().map(|p| p.port).unwrap_or(7777);
    let name = if body.server_name.trim().is_empty() {
        rec.name.clone()
    } else {
        body.server_name.trim().to_string()
    };
    let msg = satisfactory_claim_server(
        port,
        &name,
        &body.admin_password,
        body.client_password.as_deref(),
    )
    .await
    .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}
