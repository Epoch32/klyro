use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct SensorReading {
    pub chip: String,
    pub label: String,
    pub kind: String, // "temp" | "fan" | "power" | "voltage"
    pub value: f64,
    pub unit: String,
    pub high: Option<f64>,
    pub crit: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerPricingConfig {
    #[serde(default = "default_currency")]
    pub currency_symbol: String,
    #[serde(default = "default_rate")]
    pub rate_per_kwh: f64,
    #[serde(default)]
    pub tou_enabled: bool,
    #[serde(default = "default_peak_rate")]
    pub peak_rate_per_kwh: f64,
    #[serde(default = "default_offpeak_rate")]
    pub off_peak_rate_per_kwh: f64,
    #[serde(default = "default_peak_start")]
    pub peak_start_hour: u8,
    #[serde(default = "default_peak_end")]
    pub peak_end_hour: u8,
    #[serde(default = "default_base_watts")]
    pub base_system_offset_watts: f64,
    #[serde(default)]
    pub smart_plug_url: String,
}

fn default_currency() -> String {
    "$".to_string()
}
fn default_rate() -> f64 {
    0.15
}
fn default_peak_rate() -> f64 {
    0.28
}
fn default_offpeak_rate() -> f64 {
    0.10
}
fn default_peak_start() -> u8 {
    16
}
fn default_peak_end() -> u8 {
    21
}
fn default_base_watts() -> f64 {
    15.0
}

impl Default for PowerPricingConfig {
    fn default() -> Self {
        Self {
            currency_symbol: default_currency(),
            rate_per_kwh: default_rate(),
            tou_enabled: false,
            peak_rate_per_kwh: default_peak_rate(),
            off_peak_rate_per_kwh: default_offpeak_rate(),
            peak_start_hour: default_peak_start(),
            peak_end_hour: default_peak_end(),
            base_system_offset_watts: default_base_watts(),
            smart_plug_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PowerSummary {
    pub current_watts: f64,
    pub measured_sensor_watts: f64,
    pub source: String, // "ups" | "smart_plug" | "sensors" | "estimate"
    pub source_label: String,
    pub effective_rate_per_kwh: f64,
    pub is_peak_tou: bool,
    pub currency_symbol: String,
    pub daily_kwh: f64,
    pub daily_cost: f64,
    pub monthly_kwh: f64,
    pub monthly_cost: f64,
    pub yearly_cost: f64,
}

struct RaplSample {
    at: Instant,
    energy_uj: HashMap<String, u64>,
}

static PREV_RAPL: OnceLock<Mutex<Option<RaplSample>>> = OnceLock::new();

fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("power_pricing.json")
}

pub fn load_power_pricing(data_dir: &Path) -> PowerPricingConfig {
    let Ok(raw) = std::fs::read_to_string(config_path(data_dir)) else {
        return PowerPricingConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_power_pricing(
    data_dir: &Path,
    mut cfg: PowerPricingConfig,
) -> Result<PowerPricingConfig, String> {
    if cfg.currency_symbol.trim().is_empty() || cfg.currency_symbol.len() > 6 {
        cfg.currency_symbol = "$".into();
    }
    cfg.rate_per_kwh = cfg.rate_per_kwh.clamp(0.0, 50.0);
    cfg.peak_rate_per_kwh = cfg.peak_rate_per_kwh.clamp(0.0, 50.0);
    cfg.off_peak_rate_per_kwh = cfg.off_peak_rate_per_kwh.clamp(0.0, 50.0);
    cfg.peak_start_hour %= 24;
    cfg.peak_end_hour %= 24;
    cfg.base_system_offset_watts = cfg.base_system_offset_watts.clamp(0.0, 2000.0);
    cfg.smart_plug_url = cfg.smart_plug_url.trim().to_string();
    if !cfg.smart_plug_url.is_empty()
        && !cfg.smart_plug_url.starts_with("http://")
        && !cfg.smart_plug_url.starts_with("https://")
    {
        return Err("smart_plug_url must start with http:// or https://".into());
    }
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(config_path(data_dir), json).map_err(|e| e.to_string())?;
    Ok(cfg)
}

fn read_trimmed(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn read_f64(p: &Path) -> Option<f64> {
    read_trimmed(p)?.parse::<f64>().ok()
}

/// Scans Linux `/sys/class/hwmon/*` and `/sys/class/thermal/thermal_zone*` directly (no tools needed).
pub fn scan_hwmon_sensors() -> Vec<SensorReading> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") {
        for ent in entries.flatten() {
            let dir = ent.path();
            let chip = read_trimmed(&dir.join("name")).unwrap_or_else(|| {
                ent.file_name().to_string_lossy().to_string()
            });
            for idx in 1..=16 {
                // Temperatures (millidegrees C)
                let t_in = dir.join(format!("temp{idx}_input"));
                if let Some(milli) = read_f64(&t_in) {
                    let val = (milli / 1000.0 * 10.0).round() / 10.0;
                    if (-40.0..=150.0).contains(&val) {
                        let label = read_trimmed(&dir.join(format!("temp{idx}_label")))
                            .unwrap_or_else(|| format!("temp{idx}"));
                        let high = read_f64(&dir.join(format!("temp{idx}_max"))).map(|v| v / 1000.0);
                        let crit = read_f64(&dir.join(format!("temp{idx}_crit"))).map(|v| v / 1000.0);
                        out.push(SensorReading {
                            chip: chip.clone(),
                            label,
                            kind: "temp".into(),
                            value: val,
                            unit: "°C".into(),
                            high,
                            crit,
                        });
                    }
                }
                // Fans (RPM)
                let f_in = dir.join(format!("fan{idx}_input"));
                if let Some(rpm) = read_f64(&f_in) {
                    let label = read_trimmed(&dir.join(format!("fan{idx}_label")))
                        .unwrap_or_else(|| format!("fan{idx}"));
                    out.push(SensorReading {
                        chip: chip.clone(),
                        label,
                        kind: "fan".into(),
                        value: rpm.round(),
                        unit: "RPM".into(),
                        high: None,
                        crit: None,
                    });
                }
                // Power (microwatts)
                let p_avg = dir.join(format!("power{idx}_average"));
                let p_in = dir.join(format!("power{idx}_input"));
                if let Some(uw) = read_f64(&p_avg).or_else(|| read_f64(&p_in)) {
                    let watts = (uw / 1_000_000.0 * 10.0).round() / 10.0;
                    if (0.0..=2500.0).contains(&watts) {
                        let label = read_trimmed(&dir.join(format!("power{idx}_label")))
                            .unwrap_or_else(|| format!("power{idx}"));
                        out.push(SensorReading {
                            chip: chip.clone(),
                            label,
                            kind: "power".into(),
                            value: watts,
                            unit: "W".into(),
                            high: None,
                            crit: None,
                        });
                    }
                }
            }
        }
    }

    // Fallback to thermal_zone* when hwmon exposes no temps (e.g. VMs / SBCs)
    if !out.iter().any(|s| s.kind == "temp")
        && let Ok(entries) = std::fs::read_dir("/sys/class/thermal")
    {
        for ent in entries.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if !name.starts_with("thermal_zone") {
                continue;
            }
            let dir = ent.path();
            if let Some(milli) = read_f64(&dir.join("temp")) {
                let val = (milli / 1000.0 * 10.0).round() / 10.0;
                if (-40.0..=150.0).contains(&val) {
                    let label = read_trimmed(&dir.join("type")).unwrap_or(name);
                    out.push(SensorReading {
                        chip: "thermal".into(),
                        label,
                        kind: "temp".into(),
                        value: val,
                        unit: "°C".into(),
                        high: None,
                        crit: None,
                    });
                }
            }
        }
    }
    out
}

/// Samples CPU package power in Watts via Linux Intel/AMD RAPL energy counters.
pub fn sample_rapl_watts() -> Option<f64> {
    let mut curr = HashMap::new();
    let rd = std::fs::read_dir("/sys/class/powercap").ok()?;
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        // Top-level package domains only (intel-rapl:0, intel-rapl:1) to avoid double-counting subdomains
        if !name.starts_with("intel-rapl:") || name.matches(':').count() != 1 {
            continue;
        }
        let energy_path = ent.path().join("energy_uj");
        if let Some(raw) = read_trimmed(&energy_path)
            && let Ok(uj) = raw.parse::<u64>()
        {
            curr.insert(name, uj);
        }
    }
    if curr.is_empty() {
        return None;
    }

    let now = Instant::now();
    let lock = PREV_RAPL.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let watts = if let Some(prev) = guard.as_ref() {
        let dt = now.duration_since(prev.at).as_secs_f64();
        if dt >= 0.2 {
            let mut total_w = 0.0;
            for (k, &v) in &curr {
                if let Some(&old) = prev.energy_uj.get(k)
                    && v >= old
                {
                    total_w += ((v - old) as f64 / 1_000_000.0) / dt;
                }
            }
            (total_w > 0.0 && total_w < 1500.0).then_some((total_w * 10.0).round() / 10.0)
        } else {
            None
        }
    } else {
        None
    };
    *guard = Some(RaplSample {
        at: now,
        energy_uj: curr,
    });
    watts
}

/// Optionally appends NVIDIA GPU temperature & power draw when `nvidia-smi` is present.
pub async fn scan_nvidia_sensors() -> Vec<SensorReading> {
    if !Path::new("/usr/bin/nvidia-smi").exists() {
        return Vec::new();
    }
    let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,temperature.gpu,power.draw,fan.speed",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let mut readings = Vec::new();
    for (idx, line) in String::from_utf8_lossy(&out.stdout).lines().enumerate() {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 4 {
            continue;
        }
        let chip = format!("nvidia{idx}");
        if let Ok(temp) = cols[1].parse::<f64>() {
            readings.push(SensorReading {
                chip: chip.clone(),
                label: format!("{} Temp", cols[0]),
                kind: "temp".into(),
                value: temp,
                unit: "°C".into(),
                high: Some(83.0),
                crit: Some(92.0),
            });
        }
        if let Ok(w) = cols[2].parse::<f64>() {
            readings.push(SensorReading {
                chip: chip.clone(),
                label: format!("{} Power", cols[0]),
                kind: "power".into(),
                value: (w * 10.0).round() / 10.0,
                unit: "W".into(),
                high: None,
                crit: None,
            });
        }
    }
    readings
}

/// Polls an optional Shelly / Tasmota / JSON smart plug endpoint on the LAN.
pub async fn poll_smart_plug_watts(url: &str) -> Option<f64> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let out = tokio::time::timeout(
        Duration::from_millis(1800),
        Command::new("curl")
            .args(["-fsSL", "--max-time", "2", trimmed])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    extract_smart_plug_watts(&json)
}

pub fn extract_smart_plug_watts(json: &serde_json::Value) -> Option<f64> {
    // Shelly Gen2: {"apower": 64.2}, Shelly Gen1: {"power": 64.2}, Tasmota: {"StatusSNS":{"ENERGY":{"Power":64}}}
    json.get("apower")
        .and_then(|v| v.as_f64())
        .or_else(|| json.get("power").and_then(|v| v.as_f64()))
        .or_else(|| json.pointer("/StatusSNS/ENERGY/Power").and_then(|v| v.as_f64()))
        .or_else(|| json.get("watts").and_then(|v| v.as_f64()))
        .filter(|w| *w >= 0.0 && *w < 10_000.0)
}

pub fn is_hour_in_peak(hour: u8, start: u8, end: u8) -> bool {
    if start == end {
        return false;
    }
    if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

fn current_local_hour() -> u8 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    ((secs / 3600) % 24) as u8
}

pub fn compute_power_summary(
    cfg: &PowerPricingConfig,
    ups_watts: Option<f64>,
    smart_plug_watts: Option<f64>,
    sensor_watts: f64,
) -> PowerSummary {
    let (current_watts, source, source_label) = if let Some(w) = ups_watts.filter(|w| *w > 0.0) {
        (w, "ups", "UPS Wall Load (NUT)")
    } else if let Some(w) = smart_plug_watts.filter(|w| *w > 0.0) {
        (w, "smart_plug", "Smart Plug Wall Load")
    } else if sensor_watts > 0.0 {
        (
            sensor_watts + cfg.base_system_offset_watts,
            "sensors",
            "CPU/GPU Sensors + Base Offset",
        )
    } else {
        (
            cfg.base_system_offset_watts,
            "estimate",
            "Configured Base Estimate (No UPS / Power Sensor)",
        )
    };

    let hour = current_local_hour();
    let is_peak_tou = cfg.tou_enabled
        && is_hour_in_peak(hour, cfg.peak_start_hour, cfg.peak_end_hour);
    let effective_rate = if cfg.tou_enabled {
        if is_peak_tou {
            cfg.peak_rate_per_kwh
        } else {
            cfg.off_peak_rate_per_kwh
        }
    } else {
        cfg.rate_per_kwh
    };

    let daily_kwh = (current_watts * 24.0) / 1000.0;
    let monthly_kwh = daily_kwh * 30.0;
    let daily_cost = daily_kwh * effective_rate;
    let monthly_cost = monthly_kwh * effective_rate;
    let yearly_cost = daily_kwh * 365.0 * effective_rate;

    PowerSummary {
        current_watts: (current_watts * 10.0).round() / 10.0,
        measured_sensor_watts: (sensor_watts * 10.0).round() / 10.0,
        source: source.to_string(),
        source_label: source_label.to_string(),
        effective_rate_per_kwh: effective_rate,
        is_peak_tou,
        currency_symbol: cfg.currency_symbol.clone(),
        daily_kwh: (daily_kwh * 100.0).round() / 100.0,
        daily_cost: (daily_cost * 100.0).round() / 100.0,
        monthly_kwh: (monthly_kwh * 10.0).round() / 10.0,
        monthly_cost: (monthly_cost * 100.0).round() / 100.0,
        yearly_cost: (yearly_cost * 100.0).round() / 100.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_power_fallback_hierarchy_and_smart_plug_json() {
        let cfg = PowerPricingConfig {
            rate_per_kwh: 0.20,
            base_system_offset_watts: 20.0,
            ..Default::default()
        };
        // No UPS, no smart plug, no hardware power sensor -> clean estimate fallback
        let est = compute_power_summary(&cfg, None, None, 0.0);
        assert_eq!(est.source, "estimate");
        assert!((est.current_watts - 20.0).abs() < 0.1);

        // Sensors available (no UPS) -> sensors + base offset
        let sens = compute_power_summary(&cfg, None, None, 45.0);
        assert_eq!(sens.source, "sensors");
        assert!((sens.current_watts - 65.0).abs() < 0.1);

        // UPS available -> prefers wall load directly without adding base offset
        let ups = compute_power_summary(&cfg, Some(100.0), Some(80.0), 45.0);
        assert_eq!(ups.source, "ups");
        assert!((ups.current_watts - 100.0).abs() < 0.1);
        assert!((ups.daily_kwh - 2.4).abs() < 0.01);
        assert!((ups.monthly_cost - 14.4).abs() < 0.05);

        let shelly = serde_json::json!({"apower": 52.7});
        assert_eq!(extract_smart_plug_watts(&shelly), Some(52.7));
        let tasmota = serde_json::json!({"StatusSNS": {"ENERGY": {"Power": 88}}});
        assert_eq!(extract_smart_plug_watts(&tasmota), Some(88.0));

        assert!(is_hour_in_peak(18, 16, 21));
        assert!(!is_hour_in_peak(10, 16, 21));
    }
}
