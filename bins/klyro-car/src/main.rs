mod config;
mod network;
mod presence;
mod ui;

use axum::extract::State;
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
}

#[derive(Serialize)]
struct CarStateResponse {
    configured: bool,
    presence: PresenceState,
    network_mode: NetworkMode,
    allow_bulk_sync: bool,
    metered: bool,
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
    let configured = state.car_cfg.read().await.configured;
    let presence = state.presence.read().await.clone();
    let network_mode = *state.network_mode.read().await;
    Json(CarStateResponse {
        configured,
        presence,
        network_mode,
        allow_bulk_sync: network_mode.allow_bulk_sync(),
        metered: network_mode.is_metered(),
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
    cfg.configured = true;
    save_config(&state.config_path, &cfg).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pcfg = to_presence_cfg(&cfg);
    let net = detect_network_mode(&cfg.home_ssids);
    drop(cfg);

    state
        .presence
        .write()
        .await
        .evaluate(presence::ProbeReading::default(), now_secs(), &pcfg);
    *state.network_mode.write().await = net;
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
    };

    let bg_state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        loop {
            ticker.tick().await;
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
            bg_state
                .presence
                .write()
                .await
                .evaluate(probe, now_secs(), &pcfg);
            *bg_state.network_mode.write().await = net;
        }
    });

    let app = Router::new()
        .route("/", get(http_index))
        .route("/api/state", get(http_state))
        .route("/api/unlock", post(http_unlock))
        .route("/api/lock", post(http_lock))
        .route("/api/setup/discover", get(http_setup_discover))
        .route("/api/setup", post(http_setup_save))
        .with_state(state);

    tracing::info!(bind = %cli.bind, "starting klyro-car companion");
    let listener = tokio::net::TcpListener::bind(cli.bind).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
