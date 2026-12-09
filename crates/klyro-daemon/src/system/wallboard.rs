use crate::service::ControlService;
use crate::system::games::load_registry;
use crate::system::games::presets::steam_artwork;
use crate::system::games::runtime::{probe_server_state, query_a2s_info};
use crate::system::host::HostSnapshot;
use crate::system::now_unix_ms;
use crate::system::observatory::sensors::{
    compute_power_summary, load_power_pricing, poll_smart_plug_watts, sample_rapl_watts,
    scan_hwmon_sensors, scan_nvidia_sensors,
};
use crate::system::observatory::ups::{load_ups_config, probe_ups_status};
use klyro_auth::{GuestPassManager, GuestPassSummary, PassScope, UpdateGuestPassRequest};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_millis(1800);

static WALLBOARD_CACHE: OnceLock<Mutex<Option<(Instant, WallboardSnapshot)>>> = OnceLock::new();

fn wallboard_cache() -> &'static Mutex<Option<(Instant, WallboardSnapshot)>> {
    WALLBOARD_CACHE.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallboardConfig {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default)]
    pub display_key: String,
    #[serde(default = "default_mode")]
    pub default_mode: String, // "auto" | "homelab" | "party"
    #[serde(default = "klyro_core::default_true")]
    pub auto_takeover: bool,
    #[serde(default = "klyro_core::default_true")]
    pub show_games: bool,
    #[serde(default = "klyro_core::default_true")]
    pub show_workloads: bool,
    #[serde(default = "klyro_core::default_true")]
    pub show_power: bool,
}

fn default_title() -> String {
    "Klyro Wallboard".to_string()
}

fn default_mode() -> String {
    "auto".to_string()
}

impl Default for WallboardConfig {
    fn default() -> Self {
        Self {
            title: default_title(),
            display_key: String::new(),
            default_mode: default_mode(),
            auto_takeover: true,
            show_games: true,
            show_workloads: true,
            show_power: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WallboardPoolSummary {
    pub name: String,
    pub mountpoint: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub used_pct: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct WallboardWorkloadSummary {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub sleeping: bool,
    pub vcpus: u32,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WallboardGameSummary {
    pub id: String,
    pub name: String,
    pub game_name: String,
    pub state: String,
    pub primary_port: Option<u16>,
    pub players: Option<u8>,
    pub max_players: Option<u8>,
    pub map: String,
    pub artwork_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WallboardPartySummary {
    pub id: String,
    pub title: String,
    pub invite_secret: String,
    pub has_pin: bool,
    pub locked: bool,
    pub participant_count: usize,
    pub participants: Vec<String>,
    pub media_count: usize,
    pub queue_titles: Vec<String>,
    pub current_media_id: Option<String>,
    pub current_media_title: Option<String>,
    pub playback_paused: bool,
    pub is_playing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WallboardSnapshot {
    pub title: String,
    pub default_mode: String,
    pub auto_takeover: bool,
    pub show_games: bool,
    pub show_workloads: bool,
    pub show_power: bool,
    pub hostname: String,
    pub uptime_secs: u64,
    pub now_unix_ms: u64,
    pub cpu_util: f64,
    pub ram_util: f64,
    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
    pub disk_util: f64,
    pub gpu_util: f64,
    pub gpu_sessions: f64,
    pub wan_rx_mbps: f64,
    pub wan_tx_mbps: f64,
    pub peak_temp_c: Option<f64>,
    pub power_watts: Option<f64>,
    pub monthly_cost_est: Option<f64>,
    pub currency: String,
    pub ups_charge_pct: Option<f64>,
    pub ups_status: Option<String>,
    pub ups_runtime_secs: Option<u64>,
    pub pools: Vec<WallboardPoolSummary>,
    pub workloads_running: usize,
    pub workloads_sleeping: usize,
    pub workloads_total: usize,
    pub top_workloads: Vec<WallboardWorkloadSummary>,
    pub games: Vec<WallboardGameSummary>,
    pub active_party: Option<WallboardPartySummary>,
}

fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("wallboard").join("config.json")
}

pub fn load_wallboard_config(data_dir: &Path) -> WallboardConfig {
    let path = config_path(data_dir);
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(cfg) = serde_json::from_str::<WallboardConfig>(&raw)
    {
        return cfg;
    }
    let cfg = WallboardConfig::default();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = klyro_core::util::save_json_atomic(&path, &cfg, None);
    cfg
}

pub fn ensure_wallboard_pass(data_dir: &Path, passes: &GuestPassManager) -> GuestPassSummary {
    let cfg = load_wallboard_config(data_dir);
    let legacy = (!cfg.display_key.trim().is_empty()).then(|| cfg.display_key.clone());
    passes.ensure_linked_pass(PassScope::Wallboard, cfg.title, legacy, None)
}

pub fn get_hydrated_wallboard_config(
    data_dir: &Path,
    passes: &GuestPassManager,
) -> WallboardConfig {
    let mut cfg = load_wallboard_config(data_dir);
    let pass = ensure_wallboard_pass(data_dir, passes);
    cfg.display_key = pass.secret;
    cfg
}

pub fn save_wallboard_config(
    data_dir: &Path,
    passes: &GuestPassManager,
    mut next: WallboardConfig,
) -> Result<WallboardConfig, String> {
    next.title = next.title.trim().chars().take(80).collect();
    if next.title.is_empty() {
        next.title = default_title();
    }
    if !matches!(next.default_mode.as_str(), "auto" | "homelab" | "party") {
        next.default_mode = "auto".into();
    }
    let pass = ensure_wallboard_pass(data_dir, passes);
    let _ = passes.update(
        &pass.id,
        UpdateGuestPassRequest {
            label: Some(next.title.clone()),
            ..Default::default()
        },
    );
    next.display_key = String::new();
    let path = config_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    klyro_core::util::save_json_atomic(&path, &next, None).map_err(|e| e.to_string())?;
    next.display_key = pass.secret;
    Ok(next)
}

pub fn rotate_wallboard_key(
    data_dir: &Path,
    passes: &GuestPassManager,
) -> Result<WallboardConfig, String> {
    let pass = ensure_wallboard_pass(data_dir, passes);
    let rotated = passes.rotate_secret(&pass.id)?;
    let mut cfg = load_wallboard_config(data_dir);
    if !cfg.display_key.is_empty() {
        cfg.display_key = String::new();
        let _ = klyro_core::util::save_json_atomic(&config_path(data_dir), &cfg, None);
    }
    cfg.display_key = rotated.secret;
    Ok(cfg)
}

pub fn verify_wallboard_key(
    data_dir: &Path,
    passes: &GuestPassManager,
    candidate: &str,
) -> bool {
    let _ = ensure_wallboard_pass(data_dir, passes);
    passes
        .verify_secret_for_scope(candidate, |s| matches!(s, PassScope::Wallboard))
        .is_ok()
}

pub async fn collect_wallboard_snapshot(svc: &ControlService) -> WallboardSnapshot {
    {
        let guard = wallboard_cache().lock().await;
        if let Some((ts, snap)) = guard.as_ref()
            && ts.elapsed() < CACHE_TTL
        {
            return snap.clone();
        }
    }

    let snap = collect_uncached(svc).await;
    let mut guard = wallboard_cache().lock().await;
    *guard = Some((Instant::now(), snap.clone()));
    snap
}

async fn collect_uncached(svc: &ControlService) -> WallboardSnapshot {
    let cfg = load_wallboard_config(&svc.data_dir);
    let host = tokio::task::spawn_blocking(HostSnapshot::collect)
        .await
        .unwrap_or_else(|_| HostSnapshot::collect());
    let tel = svc.router.telemetry_snapshot();

    let mut sensors = scan_hwmon_sensors();
    sensors.extend(scan_nvidia_sensors().await);
    if let Some(rapl) = sample_rapl_watts()
        && rapl > 0.0
    {
        sensors.push(crate::system::observatory::sensors::SensorReading {
            chip: "intel-rapl".into(),
            label: "CPU".into(),
            kind: "power".into(),
            value: rapl,
            unit: "W".into(),
            high: None,
            crit: None,
        });
    }
    let peak_temp_c = sensors
        .iter()
        .filter(|s| s.kind == "temp" && s.value.is_finite() && s.value > 0.0)
        .map(|s| s.value)
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a| a.max(v))));

    let sensor_watts: f64 = sensors
        .iter()
        .filter(|s| s.kind == "power" && s.value.is_finite())
        .map(|s| s.value)
        .sum();
    let pricing = load_power_pricing(&svc.data_dir);
    let ups_cfg = load_ups_config(&svc.data_dir);
    let ups_status = probe_ups_status(&ups_cfg).await;
    let plug_watts = if ups_status.realpower_watts.is_none() && !pricing.smart_plug_url.is_empty() {
        poll_smart_plug_watts(&pricing.smart_plug_url).await
    } else {
        None
    };
    let power = compute_power_summary(&pricing, ups_status.realpower_watts, plug_watts, sensor_watts);
    let power_watts = (power.current_watts > 0.0).then_some(power.current_watts);

    let mut all_workloads = svc.workloads.list(&svc.raft.state().workloads);
    let workloads_total = all_workloads.len();
    let workloads_running = all_workloads
        .iter()
        .filter(|w| w.state.as_str() == "running")
        .count();
    let workloads_sleeping = all_workloads.iter().filter(|w| w.sleeping).count();
    all_workloads.sort_by_key(|w| match (w.state.as_str(), w.sleeping) {
        ("running", _) => 0,
        (_, true) => 1,
        _ => 2,
    });
    let top_workloads = all_workloads
        .into_iter()
        .take(8)
        .map(|w| WallboardWorkloadSummary {
            id: w.id,
            kind: w.kind,
            state: w.state.as_str().to_string(),
            sleeping: w.sleeping,
            vcpus: w.vcpus,
            memory_bytes: w.memory_bytes,
        })
        .collect();

    let mut games_out = Vec::new();
    let mut game_recs = load_registry(&svc.data_dir);
    game_recs.sort_by(|a, b| a.name.cmp(&b.name));
    for rec in game_recs.into_iter().take(8) {
        let state = probe_server_state(&rec.id);
        let primary_port = rec.ports.first().map(|p| p.port);
        let a2s = if state == "running"
            && let Some(qp) = rec.ports.iter().find(|p| p.is_query).map(|p| p.port)
        {
            tokio::time::timeout(Duration::from_millis(450), query_a2s_info(qp))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let art = steam_artwork(rec.game_appid);
        games_out.push(WallboardGameSummary {
            id: rec.id,
            name: rec.name,
            game_name: rec.game_name,
            state,
            primary_port,
            players: a2s.as_ref().map(|a| a.players),
            max_players: a2s.as_ref().map(|a| a.max_players),
            map: a2s.map(|a| a.map).unwrap_or_default(),
            artwork_url: art.header_url,
        });
    }
    games_out.sort_by_key(|g| if g.state == "running" { 0 } else { 1 });

    let active_party = pick_active_party(svc);
    let pools = host
        .storage_pools
        .into_iter()
        .take(6)
        .map(|p| WallboardPoolSummary {
            name: p.name,
            mountpoint: p.mountpoint,
            used_bytes: p.used_bytes,
            total_bytes: p.total_bytes,
            used_pct: p.used_pct,
        })
        .collect();

    WallboardSnapshot {
        title: cfg.title,
        default_mode: cfg.default_mode,
        auto_takeover: cfg.auto_takeover,
        show_games: cfg.show_games,
        show_workloads: cfg.show_workloads,
        show_power: cfg.show_power,
        hostname: host.hostname,
        uptime_secs: host.uptime_secs,
        now_unix_ms: now_unix_ms(),
        cpu_util: tel.local_cpu_util,
        ram_util: tel.local_ram_util,
        ram_used_bytes: host.mem_used_bytes,
        ram_total_bytes: host.mem_total_bytes,
        disk_util: tel.local_disk_util,
        gpu_util: tel.local_gpu_util,
        gpu_sessions: tel.local_gpu_sessions,
        wan_rx_mbps: tel.local_wan_rx_mbps,
        wan_tx_mbps: tel.local_wan_tx_mbps,
        peak_temp_c,
        power_watts,
        monthly_cost_est: (power.monthly_cost > 0.0).then_some(power.monthly_cost),
        currency: power.currency_symbol,
        ups_charge_pct: ups_status.battery_charge_pct.map(f64::from),
        ups_status: (!ups_status.state.is_empty()).then_some(ups_status.state),
        ups_runtime_secs: ups_status.runtime_secs,
        pools,
        workloads_running,
        workloads_sleeping,
        workloads_total,
        top_workloads,
        games: games_out,
        active_party,
    }
}

fn pick_active_party(svc: &ControlService) -> Option<WallboardPartySummary> {
    let open: Vec<_> = svc
        .party
        .list_lobbies()
        .into_iter()
        .filter(|l| !l.closed)
        .collect();
    let mut best: Option<(u8, WallboardPartySummary)> = None;
    for l in open {
        let Ok(snap) = svc.party.get_admin_snapshot(&l.id) else {
            continue;
        };
        let current_media = snap
            .playback
            .media_id
            .as_ref()
            .and_then(|mid| snap.media_queue.iter().find(|m| &m.id == mid));
        let is_playing = current_media.is_some() && !snap.playback.paused;
        let rank = if is_playing {
            0
        } else if !snap.media_queue.is_empty() {
            1
        } else if l.participant_count > 0 {
            2
        } else {
            3
        };
        let participants: Vec<String> = snap
            .participants
            .iter()
            .filter(|p| p.connected && p.id != "tv-wallboard")
            .map(|p| p.username.clone())
            .take(8)
            .collect();
        let queue_titles = snap
            .media_queue
            .iter()
            .map(|m| m.title.clone())
            .take(6)
            .collect();
        let summary = WallboardPartySummary {
            id: l.id,
            title: l.title,
            invite_secret: l.invite_secret,
            has_pin: l.has_pin,
            locked: l.locked,
            participant_count: participants.len(),
            participants,
            media_count: snap.media_queue.len(),
            queue_titles,
            current_media_id: snap.playback.media_id.clone(),
            current_media_title: current_media.map(|m| m.title.clone()),
            playback_paused: snap.playback.paused,
            is_playing,
        };
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((rank, summary));
        }
    }
    best.map(|(_, s)| s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::party::{CreateLobbyRequest, PartyManager};
    use klyro_vault::{MasterKey, Vault};
    use std::sync::Arc;

    #[test]
    fn wallboard_config_persists_verifies_and_rotates_key() {
        let dir = std::env::temp_dir().join(format!("klyro_wallboard_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let passes = GuestPassManager::open(&dir, vault);

        let initial = get_hydrated_wallboard_config(&dir, &passes);
        assert!(!initial.display_key.is_empty());
        assert!(verify_wallboard_key(&dir, &passes, &initial.display_key));
        assert!(!verify_wallboard_key(&dir, &passes, "wrong-key"));

        let saved = save_wallboard_config(
            &dir,
            &passes,
            WallboardConfig {
                title: "Den TV".into(),
                display_key: "ignored".into(),
                default_mode: "party".into(),
                auto_takeover: true,
                show_games: false,
                show_workloads: true,
                show_power: true,
            },
        )
        .unwrap();
        assert_eq!(saved.title, "Den TV");
        assert_eq!(saved.default_mode, "party");
        assert_eq!(saved.display_key, initial.display_key);

        let rotated = rotate_wallboard_key(&dir, &passes).unwrap();
        assert_ne!(rotated.display_key, initial.display_key);
        assert!(!verify_wallboard_key(&dir, &passes, &initial.display_key));
        assert!(verify_wallboard_key(&dir, &passes, &rotated.display_key));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tv_receiver_session_is_deterministic_and_read_only() {
        let dir = std::env::temp_dir().join(format!("klyro_wallboard_tv_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let passes = GuestPassManager::open(&dir, vault.clone());
        let mgr = PartyManager::open(&dir, vault, passes);
        let lobby = mgr
            .create_lobby(CreateLobbyRequest {
                title: "Movie Night".into(),
                pin: Some("1234".into()),
                allow_member_uploads: true,
                auto_approve_bytes: None,
                max_file_bytes: None,
                keep_media: Some(false),
                storage_dir: None,
            })
            .unwrap();

        let (tok1, claims1) = mgr.issue_tv_receiver_session(&lobby.id).unwrap();
        let (tok2, claims2) = mgr.issue_tv_receiver_session(&lobby.id).unwrap();
        assert_eq!(claims1.participant_id, "tv-wallboard");
        assert_eq!(claims2.participant_id, "tv-wallboard");
        assert!(!claims1.is_admin);
        assert!(mgr.verify_session(&lobby.id, &tok1).is_ok());
        assert!(mgr.verify_session(&lobby.id, &tok2).is_ok());

        mgr.close_and_delete_lobby(&lobby.id, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
