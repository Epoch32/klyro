use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::process::Command;

static UPS_CACHE: OnceLock<RwLock<Option<(Instant, String, UpsStatusSnapshot)>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsConfig {
    /// Disabled by default so users without a UPS experience zero errors or polling overhead.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ups_name")]
    pub ups_name: String,
    #[serde(default)]
    pub auto_shutdown_enabled: bool,
    #[serde(default = "default_batt_pct")]
    pub shutdown_battery_pct: u8,
    #[serde(default = "default_runtime_secs")]
    pub shutdown_runtime_secs: u64,
    #[serde(default = "klyro_core::default_true")]
    pub stop_workloads_first: bool,
    #[serde(default = "klyro_core::default_true")]
    pub sync_filesystems: bool,
}

fn default_ups_name() -> String {
    "ups@localhost".to_string()
}
fn default_batt_pct() -> u8 {
    20
}
fn default_runtime_secs() -> u64 {
    300
}

impl Default for UpsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ups_name: default_ups_name(),
            auto_shutdown_enabled: false,
            shutdown_battery_pct: default_batt_pct(),
            shutdown_runtime_secs: default_runtime_secs(),
            stop_workloads_first: true,
            sync_filesystems: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UpsStatusSnapshot {
    pub enabled: bool,
    pub nut_installed: bool,
    pub connected: bool,
    /// "disabled" | "nut_missing" | "online" | "on_battery" | "low_battery" | "unreachable"
    pub state: String,
    pub ups_name: String,
    pub model: String,
    pub status_flags: String,
    pub battery_charge_pct: Option<u8>,
    pub runtime_secs: Option<u64>,
    pub load_pct: Option<u8>,
    pub realpower_watts: Option<f64>,
    pub nominal_watts: Option<f64>,
    pub input_voltage: Option<f64>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpsDetectResult {
    pub nut_installed: bool,
    pub nut_devices: Vec<String>,
    pub usb_candidates: Vec<String>,
}

fn cfg_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ups_config.json")
}

pub fn load_ups_config(data_dir: &Path) -> UpsConfig {
    klyro_core::util::load_json_or_default(&cfg_path(data_dir))
}

pub fn validate_ups_name(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 96
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'-' | b'_' | b':'))
    {
        return Err("ups_name must look like 'ups@localhost' or 'apc@192.168.1.10'".into());
    }
    Ok(s.to_string())
}

pub fn save_ups_config(data_dir: &Path, mut cfg: UpsConfig) -> Result<UpsConfig, String> {
    if !cfg.ups_name.trim().is_empty() {
        cfg.ups_name = validate_ups_name(&cfg.ups_name)?;
    } else {
        cfg.ups_name = default_ups_name();
    }
    cfg.shutdown_battery_pct = cfg.shutdown_battery_pct.clamp(5, 90);
    cfg.shutdown_runtime_secs = cfg.shutdown_runtime_secs.clamp(60, 7200);
    klyro_core::util::save_json_atomic(&cfg_path(data_dir), &cfg, None)?;
    Ok(cfg)
}

pub fn nut_installed() -> bool {
    klyro_host_ops::host::binary_exists("upsc") || klyro_host_ops::host::binary_exists("upsd")
}

pub fn parse_upsc_output(stdout: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in stdout.lines() {
        if let Some((k, v)) = line.split_once(':') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

pub fn snapshot_from_upsc(cfg: &UpsConfig, vars: &HashMap<String, String>) -> UpsStatusSnapshot {
    let status_flags = vars.get("ups.status").cloned().unwrap_or_default();
    let charge = vars
        .get("battery.charge")
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v.round().clamp(0.0, 100.0) as u8);
    let runtime = vars
        .get("battery.runtime")
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v.round().max(0.0) as u64);
    let load = vars
        .get("ups.load")
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v.round().clamp(0.0, 100.0) as u8);
    let nominal = vars
        .get("ups.realpower.nominal")
        .and_then(|v| v.parse::<f64>().ok());
    let realpower = vars
        .get("ups.realpower")
        .and_then(|v| v.parse::<f64>().ok())
        .or_else(|| match (nominal, load) {
            (Some(nom), Some(l)) => Some((nom * (l as f64) / 100.0 * 10.0).round() / 10.0),
            _ => None,
        });
    let input_v = vars
        .get("input.voltage")
        .and_then(|v| v.parse::<f64>().ok());
    let model = vars
        .get("device.model")
        .or_else(|| vars.get("ups.model"))
        .cloned()
        .unwrap_or_else(|| "NUT UPS".into());

    let state = if status_flags.contains("LB") {
        "low_battery"
    } else if status_flags.contains("OB") {
        "on_battery"
    } else {
        "online"
    };

    UpsStatusSnapshot {
        enabled: cfg.enabled,
        nut_installed: true,
        connected: true,
        state: state.to_string(),
        ups_name: cfg.ups_name.clone(),
        model,
        status_flags,
        battery_charge_pct: charge,
        runtime_secs: runtime,
        load_pct: load,
        realpower_watts: realpower,
        nominal_watts: nominal,
        input_voltage: input_v,
        note: String::new(),
    }
}

/// Probes UPS status gracefully. When disabled (no UPS), returns immediately with zero subprocesses.
pub async fn probe_ups_status(cfg: &UpsConfig) -> UpsStatusSnapshot {
    let has_nut = nut_installed();
    if !cfg.enabled {
        return UpsStatusSnapshot {
            enabled: false,
            nut_installed: has_nut,
            connected: false,
            state: "disabled".into(),
            ups_name: cfg.ups_name.clone(),
            model: String::new(),
            status_flags: String::new(),
            battery_charge_pct: None,
            runtime_secs: None,
            load_pct: None,
            realpower_watts: None,
            nominal_watts: None,
            input_voltage: None,
            note: "UPS monitoring is disabled (optional). Klyro runs cleanly without a UPS.".into(),
        };
    }
    if !has_nut {
        return UpsStatusSnapshot {
            enabled: true,
            nut_installed: false,
            connected: false,
            state: "nut_missing".into(),
            ups_name: cfg.ups_name.clone(),
            model: String::new(),
            status_flags: String::new(),
            battery_charge_pct: None,
            runtime_secs: None,
            load_pct: None,
            realpower_watts: None,
            nominal_watts: None,
            input_voltage: None,
            note: "Install NUT client (nut-client) to query your UPS.".into(),
        };
    }

    let res = tokio::time::timeout(
        Duration::from_secs(3),
        Command::new("upsc").arg(&cfg.ups_name).output(),
    )
    .await;

    let snap = match res {
        Ok(Ok(out)) if out.status.success() => {
            let vars = parse_upsc_output(&String::from_utf8_lossy(&out.stdout));
            snapshot_from_upsc(cfg, &vars)
        }
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            UpsStatusSnapshot {
                enabled: true,
                nut_installed: true,
                connected: false,
                state: "unreachable".into(),
                ups_name: cfg.ups_name.clone(),
                model: String::new(),
                status_flags: String::new(),
                battery_charge_pct: None,
                runtime_secs: None,
                load_pct: None,
                realpower_watts: None,
                nominal_watts: None,
                input_voltage: None,
                note: if err.is_empty() {
                    format!("Could not reach NUT UPS '{}'", cfg.ups_name)
                } else {
                    err
                },
            }
        }
        _ => UpsStatusSnapshot {
            enabled: true,
            nut_installed: true,
            connected: false,
            state: "unreachable".into(),
            ups_name: cfg.ups_name.clone(),
            model: String::new(),
            status_flags: String::new(),
            battery_charge_pct: None,
            runtime_secs: None,
            load_pct: None,
            realpower_watts: None,
            nominal_watts: None,
            input_voltage: None,
            note: format!("Timed out contacting '{}'", cfg.ups_name),
        },
    };
    let cache = UPS_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = cache.write() {
        *guard = Some((Instant::now(), cfg.ups_name.clone(), snap.clone()));
    }
    snap
}

/// Returns a cached UPS probe when fresh within `max_age` to avoid duplicate `upsc` polling.
pub async fn probe_ups_status_cached(cfg: &UpsConfig, max_age: Duration) -> UpsStatusSnapshot {
    if !cfg.enabled {
        return probe_ups_status(cfg).await;
    }
    let cache = UPS_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read()
        && let Some((ts, name, snap)) = guard.as_ref()
        && name == &cfg.ups_name
        && ts.elapsed() < max_age
    {
        return snap.clone();
    }
    probe_ups_status(cfg).await
}

/// On-demand USB & local NUT UPS auto-detection.
pub async fn detect_local_ups_devices() -> UpsDetectResult {
    let has_nut = nut_installed();
    let mut nut_devices = Vec::new();
    if has_nut
        && let Ok(out) = Command::new("upsc").args(["-l", "localhost"]).output().await
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let name = line.trim();
            if !name.is_empty() {
                nut_devices.push(format!("{name}@localhost"));
            }
        }
    }

    let mut usb_candidates = Vec::new();
    let ups_vendors = ["051d:", "0764:", "0463:", "09ae:", "0665:"];
    if let Ok(out) = Command::new("lsusb").output().await
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let lc = line.to_ascii_lowercase();
            if ups_vendors.iter().any(|v| lc.contains(v)) || lc.contains("ups") {
                usb_candidates.push(line.trim().to_string());
            }
        }
    }

    UpsDetectResult {
        nut_installed: has_nut,
        nut_devices,
        usb_candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_upsc_and_handles_disabled_no_ups_gracefully() {
        let vars = parse_upsc_output(
            "device.model: Back-UPS RS 1500G\nups.status: OL\nbattery.charge: 100\nbattery.runtime: 2450\nups.load: 22\nups.realpower.nominal: 865\ninput.voltage: 121.0\n",
        );
        let cfg = UpsConfig {
            enabled: true,
            ..Default::default()
        };
        let snap = snapshot_from_upsc(&cfg, &vars);
        assert_eq!(snap.state, "online");
        assert_eq!(snap.battery_charge_pct, Some(100));
        assert_eq!(snap.realpower_watts, Some(190.3));

        // Disabled config must default to off
        let default_cfg = UpsConfig::default();
        assert!(!default_cfg.enabled);
    }
}
