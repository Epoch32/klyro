mod config;
mod network;
mod presence;
mod sync;
mod ui;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use config::{CarConfig, default_config_path, load_config, save_config};
use network::{NetworkMode, current_wifi_ssid, detect_network_mode};
use presence::{
    PairedDevice, PresenceConfig, PresenceState, hash_pin, list_paired_bluetooth_devices,
    probe_bluez,
};
use sync::{
    RemoteWorkload, fetch_status, parse_server_or_pass_input, poll_pairing, redeem_car_pass,
    request_pairing, send_heartbeat, wake_workload,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

#[derive(Debug, Parser)]
#[command(
    name = "klyro-car",
    version,
    about = "Klyro Pi 5 Car Companion (Bluetooth phone presence auto-lock & touch UI)"
)]
struct Cli {
    #[arg(long, default_value = "127.0.0.1:8090")]
    bind: SocketAddr,

    /// Path to persistent car config JSON.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Optional override for paired phone Bluetooth MAC address.
    #[arg(long)]
    phone_mac: Option<String>,

    /// Optional override for minimum Bluetooth RSSI (dBm).
    #[arg(long)]
    rssi_threshold: Option<i32>,

    /// Optional override for grace period seconds before locking.
    #[arg(long)]
    grace_secs: Option<u64>,

    /// Optional fallback PIN for manual unlock when phone is dead/absent.
    #[arg(long)]
    pin: Option<String>,

    /// Home Wi-Fi SSIDs (can be passed multiple times).
    #[arg(long = "home-ssid")]
    home_ssids: Vec<String>,
}

#[derive(Clone)]
struct AppState {
    config_path: PathBuf,
    car_cfg: Arc<RwLock<CarConfig>>,
    presence: Arc<RwLock<PresenceState>>,
    network_mode: Arc<RwLock<NetworkMode>>,
    session_token: Arc<RwLock<Option<String>>>,
    server_connected: Arc<RwLock<bool>>,
    remote_workloads: Arc<RwLock<Vec<RemoteWorkload>>>,
}

#[derive(Serialize)]
struct CarStateResponse {
    configured: bool,
    presence: PresenceState,
    network_mode: NetworkMode,
    allow_bulk_sync: bool,
    metered: bool,
    server_configured: bool,
    server_connected: bool,
    workloads: Vec<RemoteWorkload>,
}

#[derive(Serialize)]
struct DiscoverResponse {
    current_wifi_ssid: Option<String>,
    paired_devices: Vec<PairedDevice>,
    config: CarConfig,
}

#[derive(Deserialize)]
struct UnlockRequest {
    pin: String,
}

#[derive(Deserialize)]
struct SaveSetupRequest {
    home_ssids: Vec<String>,
    phone_mac: Option<String>,
    pin: Option<String>,
    server_input: Option<String>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn to_presence_cfg(cfg: &CarConfig) -> PresenceConfig {
    PresenceConfig {
        phone_mac: cfg.phone_mac.clone(),
        rssi_threshold: cfg.rssi_threshold,
        grace_secs: cfg.grace_secs,
        pin_sha256: cfg.pin_sha256.clone(),
    }
}

async fn http_index() -> Html<&'static str> {
    Html(ui::TOUCH_UI_HTML)
}

async fn http_state(State(state): State<AppState>) -> Json<CarStateResponse> {
    let cfg = state.car_cfg.read().await;
    let configured = cfg.configured;
    let server_configured =
        cfg.server_url.is_some() && cfg.pass_id.is_some() && cfg.pass_secret.is_some();
    drop(cfg);
    let presence = state.presence.read().await.clone();
    let network_mode = *state.network_mode.read().await;
    let server_connected = *state.server_connected.read().await;
    let workloads = state.remote_workloads.read().await.clone();
    Json(CarStateResponse {
        configured,
        presence,
        network_mode,
        allow_bulk_sync: network_mode.allow_bulk_sync(),
        metered: network_mode.is_metered(),
        server_configured,
        server_connected,
        workloads,
    })
}

async fn http_unlock(
    State(state): State<AppState>,
    Json(body): Json<UnlockRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let pcfg = to_presence_cfg(&*state.car_cfg.read().await);
    let mut guard = state.presence.write().await;
    if guard.unlock_with_pin(&body.pin, &pcfg) {
        Ok(Json(serde_json::json!({ "ok": true })))
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

async fn http_lock(State(state): State<AppState>) -> Json<serde_json::Value> {
    state.presence.write().await.lock_now();
    Json(serde_json::json!({ "ok": true }))
}

async fn http_setup_discover(State(state): State<AppState>) -> Json<DiscoverResponse> {
    let current_wifi_ssid = current_wifi_ssid("wlan0");
    let paired_devices = tokio::task::spawn_blocking(list_paired_bluetooth_devices)
        .await
        .unwrap_or_default();
    let config = state.car_cfg.read().await.clone();
    Json(DiscoverResponse {
        current_wifi_ssid,
        paired_devices,
        config,
    })
}

async fn http_setup_save(
    State(state): State<AppState>,
    Json(body): Json<SaveSetupRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let mut cfg = state.car_cfg.write().await;
    cfg.home_ssids = body
        .home_ssids
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cfg.phone_mac = body
        .phone_mac
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(pin) = body.pin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cfg.pin_sha256 = Some(hash_pin(pin));
    }
    if let Some(srv) = body.server_input.as_deref() {
        let (url, pid, sec) = parse_server_or_pass_input(srv);
        cfg.server_url = url;
        if pid.is_some() {
            cfg.pass_id = pid;
        }
        if sec.is_some() {
            cfg.pass_secret = sec;
        }
    }
    cfg.configured = true;
    save_config(&state.config_path, &cfg).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pcfg = to_presence_cfg(&cfg);
    let net = detect_network_mode(&cfg.home_ssids);
    drop(cfg);

    *state.session_token.write().await = None;
    *state.server_connected.write().await = false;
    state
        .presence
        .write()
        .await
        .evaluate(presence::ProbeReading::default(), now_secs(), &pcfg);
    *state.network_mode.write().await = net;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct PairStartRequest {
    server_url: String,
    device_name: Option<String>,
}

#[derive(Deserialize)]
struct PairPollQuery {
    server_url: String,
    request_id: String,
}

async fn http_pair_start(
    Json(body): Json<PairStartRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let base = body.server_url.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let name = body
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Klyro Car (Pi 5)");
    let (request_id, code) = request_pairing(&base, name)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(serde_json::json!({
        "request_id": request_id,
        "code": code,
        "server_url": base,
    })))
}

async fn http_pair_poll(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<PairPollQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let res = poll_pairing(&q.server_url, &q.request_id)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    if res.status == "approved"
        && let (Some(pid), Some(sec)) = (res.pass_id.clone(), res.pass_secret.clone())
    {
        let mut cfg = state.car_cfg.write().await;
        cfg.server_url = Some(q.server_url.trim().trim_end_matches('/').to_string());
        cfg.pass_id = Some(pid);
        cfg.pass_secret = Some(sec);
        cfg.configured = true;
        save_config(&state.config_path, &cfg).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        *state.session_token.write().await = None;
    }
    Ok(Json(serde_json::json!({ "status": res.status })))
}

async fn http_wake_workload(
    State(state): State<AppState>,
    Path(wid): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if state.presence.read().await.locked {
        return Err(StatusCode::FORBIDDEN);
    }
    let cfg = state.car_cfg.read().await.clone();
    let (Some(url), Some(pid)) = (cfg.server_url.as_deref(), cfg.pass_id.as_deref()) else {
        return Err(StatusCode::PRECONDITION_FAILED);
    };
    let tok = state
        .session_token
        .read()
        .await
        .clone()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    wake_workload(url, pid, &tok, &wid)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "klyro_car=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let config_path = cli.config.unwrap_or_else(default_config_path);
    let mut car_cfg = load_config(&config_path);
    if cli.phone_mac.is_some() {
        car_cfg.phone_mac = cli.phone_mac;
        car_cfg.configured = true;
    }
    if cli.rssi_threshold.is_some() {
        car_cfg.rssi_threshold = cli.rssi_threshold;
    }
    if let Some(g) = cli.grace_secs {
        car_cfg.grace_secs = g;
    }
    if let Some(pin) = cli.pin.as_deref() {
        car_cfg.pin_sha256 = Some(hash_pin(pin));
    }
    if !cli.home_ssids.is_empty() {
        car_cfg.home_ssids = cli.home_ssids;
        car_cfg.configured = true;
    }

    let initial_net = detect_network_mode(&car_cfg.home_ssids);
    let state = AppState {
        config_path,
        car_cfg: Arc::new(RwLock::new(car_cfg)),
        presence: Arc::new(RwLock::new(PresenceState::default())),
        network_mode: Arc::new(RwLock::new(initial_net)),
        session_token: Arc::new(RwLock::new(None)),
        server_connected: Arc::new(RwLock::new(false)),
        remote_workloads: Arc::new(RwLock::new(Vec::new())),
    };

    let bg_state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        let mut tick_count: u64 = 0;
        loop {
            ticker.tick().await;
            tick_count += 1;
            let cfg = bg_state.car_cfg.read().await.clone();
            let pcfg = to_presence_cfg(&cfg);
            let probe = match pcfg.phone_mac.as_deref() {
                Some(mac) => probe_bluez(mac),
                None => presence::ProbeReading {
                    connected: true,
                    rssi_dbm: None,
                },
            };
            let net = detect_network_mode(&cfg.home_ssids);
            let (driver_present, locked) = {
                let mut p = bg_state.presence.write().await;
                p.evaluate(probe, now_secs(), &pcfg);
                (p.driver_present, p.locked)
            };
            *bg_state.network_mode.write().await = net;

            if tick_count % 5 == 1
                && net != NetworkMode::Offline
                && let (Some(url), Some(pid), Some(sec)) = (
                    cfg.server_url.as_deref(),
                    cfg.pass_id.as_deref(),
                    cfg.pass_secret.as_deref(),
                )
            {
                let mut tok = bg_state.session_token.read().await.clone();
                if tok.is_none()
                    && let Ok(new_tok) = redeem_car_pass(url, pid, sec).await
                {
                    *bg_state.session_token.write().await = Some(new_tok.clone());
                    tok = Some(new_tok);
                }
                if let Some(t) = tok {
                    let net_str = match net {
                        NetworkMode::HomeWifi => "home_wifi",
                        NetworkMode::BluetoothTether => "bluetooth",
                        NetworkMode::Offline => "offline",
                    };
                    let hb_ok = send_heartbeat(
                        url,
                        pid,
                        &t,
                        driver_present,
                        locked,
                        net_str,
                        probe.rssi_dbm,
                    )
                    .await
                    .is_ok();
                    if hb_ok {
                        *bg_state.server_connected.write().await = true;
                        if let Ok(w) = fetch_status(url, pid, &t).await {
                            *bg_state.remote_workloads.write().await = w;
                        }
                    } else {
                        *bg_state.server_connected.write().await = false;
                        *bg_state.session_token.write().await = None;
                    }
                }
            } else if net == NetworkMode::Offline {
                *bg_state.server_connected.write().await = false;
            }
        }
    });

    let app = Router::new()
        .route("/", get(http_index))
        .route("/api/state", get(http_state))
        .route("/api/unlock", post(http_unlock))
        .route("/api/lock", post(http_lock))
        .route("/api/workloads/{id}/wake", post(http_wake_workload))
        .route("/api/pair/start", post(http_pair_start))
        .route("/api/pair/poll", get(http_pair_poll))
        .route("/api/setup/discover", get(http_setup_discover))
        .route("/api/setup", post(http_setup_save))
        .with_state(state);

    tracing::info!(bind = %cli.bind, "starting klyro-car companion");
    let listener = tokio::net::TcpListener::bind(cli.bind).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
