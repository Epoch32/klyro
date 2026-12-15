use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarConfig {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub home_ssids: Vec<String>,
    #[serde(default)]
    pub phone_mac: Option<String>,
    #[serde(default = "default_rssi")]
    pub rssi_threshold: Option<i32>,
    #[serde(default = "default_grace")]
    pub grace_secs: u64,
    #[serde(default)]
    pub pin_sha256: Option<String>,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub pass_id: Option<String>,
    #[serde(default)]
    pub pass_secret: Option<String>,
}

fn default_rssi() -> Option<i32> {
    Some(-75)
}

fn default_grace() -> u64 {
    15
}

impl Default for CarConfig {
    fn default() -> Self {
        Self {
            configured: false,
            home_ssids: Vec::new(),
            phone_mac: None,
            rssi_threshold: default_rssi(),
            grace_secs: default_grace(),
            pin_sha256: None,
            server_url: None,
            pass_id: None,
            pass_secret: None,
        }
    }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".config/klyro/car.json")
    } else {
        PathBuf::from("/var/lib/klyro/car.json")
    }
}

pub fn load_config(path: &Path) -> CarConfig {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(path: &Path, cfg: &CarConfig) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(path, json)?;
    Ok(())
}
