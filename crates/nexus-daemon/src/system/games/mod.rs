//! Dedicated game server catalog, SteamCMD OCI runtime, A2S query, and config file management.

pub mod discover;
pub mod files;
pub mod presets;
pub mod runtime;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GamePort {
    pub port: u16,
    pub protocol: String, // "udp" | "tcp" | "both"
    pub label: String,
    #[serde(default)]
    pub is_query: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameMount {
    pub host_subdir: String,
    pub container_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEnvField {
    pub key: String,
    pub label: String,
    pub default_value: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub help: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameArtwork {
    pub header_url: String,
    pub hero_url: String,
    pub logo_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GamePreset {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub game_appid: u32,
    pub server_appid: u32,
    pub oci_image: String,
    pub runtime_badge: String, // "Linux Native" | "Wine / Proton" | "SteamCMD"
    pub recommended_cpus: u32,
    pub recommended_mem_mib: u64,
    pub ports: Vec<GamePort>,
    pub mounts: Vec<GameMount>,
    pub env_fields: Vec<GameEnvField>,
    pub artwork: GameArtwork,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameServerRecord {
    pub id: String,
    pub name: String,
    pub preset_id: String,
    pub game_name: String,
    pub game_appid: u32,
    pub server_appid: u32,
    pub oci_image: String,
    pub runtime_badge: String,
    pub cpus: u32,
    pub mem_mib: u64,
    pub ports: Vec<GamePort>,
    pub mounts: Vec<GameMount>,
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub startup_cmd: String,
    #[serde(default)]
    pub steam_branch: String,
    #[serde(default = "default_true")]
    pub autostart: bool,
    pub created_at_ms: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct A2sStatus {
    pub reachable: bool,
    pub server_name: String,
    pub map: String,
    pub players: u8,
    pub max_players: u8,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteamProgress {
    pub phase: String,
    pub percent: f64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GameServerView {
    #[serde(flatten)]
    pub record: GameServerRecord,
    pub state: String, // "running" | "starting" | "stopped" | "failed"
    pub artwork: GameArtwork,
    pub data_dir: String,
    pub primary_port: Option<u16>,
    pub a2s: Option<A2sStatus>,
    pub steam_progress: Option<SteamProgress>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditableFileEntry {
    pub rel_path: String,
    pub size_bytes: u64,
}

pub fn games_root(data_dir: &Path) -> PathBuf {
    data_dir.join("games")
}

pub fn server_dir(data_dir: &Path, id: &str) -> PathBuf {
    games_root(data_dir).join(id)
}

pub fn validate_server_id(raw: &str) -> Result<String, String> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.len() < 2
        || clean.len() > 40
        || !clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || clean.starts_with('-')
        || clean.ends_with('-')
    {
        return Err("server id must be 2..=40 lowercase letters, digits, or '-'".into());
    }
    Ok(clean)
}

pub fn load_registry(data_dir: &Path) -> Vec<GameServerRecord> {
    let path = games_root(data_dir).join("registry.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_registry(data_dir: &Path, items: &[GameServerRecord]) -> Result<(), String> {
    let root = games_root(data_dir);
    fs::create_dir_all(&root).map_err(|e| format!("mkdir games dir: {e}"))?;
    let path = root.join("registry.json");
    let tmp = root.join("registry.json.tmp");
    let json = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).map_err(|e| format!("write games registry: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("rename games registry: {e}"))?;
    Ok(())
}
