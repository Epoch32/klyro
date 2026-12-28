use serde::Serialize;
use sha2::{Digest, Sha256};
use std::process::Command;
use subtle::ConstantTimeEq;

#[derive(Debug, Clone)]
pub struct PresenceConfig {
    pub phone_mac: Option<String>,
    pub rssi_threshold: Option<i32>,
    pub grace_secs: u64,
    pub pin_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProbeReading {
    pub connected: bool,
    pub rssi_dbm: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresenceState {
    pub driver_present: bool,
    pub locked: bool,
    pub rssi_dbm: Option<i32>,
    pub manual_pin_unlocked: bool,
    pub away_since_secs: Option<u64>,
}

impl Default for PresenceState {
    fn default() -> Self {
        Self {
            driver_present: false,
            locked: true,
            rssi_dbm: None,
            manual_pin_unlocked: false,
            away_since_secs: None,
        }
    }
}

impl PresenceState {
    pub fn evaluate(&mut self, probe: ProbeReading, now_secs: u64, cfg: &PresenceConfig) {
        self.rssi_dbm = probe.rssi_dbm;

        if cfg.phone_mac.is_none() {
            self.driver_present = true;
            if !self.manual_pin_unlocked {
                self.locked = false;
            }
            return;
        }

        let in_range = probe.connected
            && match (cfg.rssi_threshold, probe.rssi_dbm) {
                (Some(min_rssi), Some(rssi)) => rssi >= min_rssi,
                _ => true,
            };

        if in_range {
            self.driver_present = true;
            self.away_since_secs = None;
            self.manual_pin_unlocked = false;
            self.locked = false;
            return;
        }

        self.driver_present = false;
        if self.manual_pin_unlocked {
            return;
        }

        let away_since = *self.away_since_secs.get_or_insert(now_secs);
        if now_secs.saturating_sub(away_since) >= cfg.grace_secs {
            self.locked = true;
        }
    }

    pub fn unlock_with_pin(&mut self, pin: &str, cfg: &PresenceConfig) -> bool {
        let Some(expected) = cfg.pin_sha256.as_deref() else {
            return false;
        };
        if verify_pin(pin, expected) {
            self.manual_pin_unlocked = true;
            self.locked = false;
            true
        } else {
            false
        }
    }

    pub fn lock_now(&mut self) {
        self.manual_pin_unlocked = false;
        self.locked = true;
    }
}

pub fn hash_pin(pin: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"klyro-car-pin-v1:");
    hasher.update(pin.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn verify_pin(pin: &str, expected_hex: &str) -> bool {
    let actual = hash_pin(pin);
    actual
        .as_bytes()
        .ct_eq(expected_hex.trim().to_ascii_lowercase().as_bytes())
        .into()
}

#[derive(Debug, Clone, Serialize)]
pub struct PairedDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
}

pub fn parse_bluetoothctl_devices(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Device ")?;
            let (mac, name) = rest.split_once(' ')?;
            let mac = mac.trim();
            let name = name.trim();
            if mac.is_empty() {
                None
            } else {
                Some((
                    mac.to_string(),
                    if name.is_empty() { mac.to_string() } else { name.to_string() },
                ))
            }
        })
        .collect()
}

pub fn list_paired_bluetooth_devices() -> Vec<PairedDevice> {
    let raw = Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .or_else(|| {
            Command::new("bluetoothctl")
                .args(["paired-devices"])
                .output()
                .ok()
                .filter(|o| o.status.success())
        });
    let Some(out) = raw else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    parse_bluetoothctl_devices(&text)
        .into_iter()
        .map(|(mac, name)| {
            let connected = probe_bluez(&mac).connected;
            PairedDevice {
                mac,
                name,
                connected,
            }
        })
        .collect()
}

pub fn probe_bluez(phone_mac: &str) -> ProbeReading {
    let info = Command::new("bluetoothctl")
        .args(["info", phone_mac])
        .output();
    let connected = match info {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines()
                .any(|l| l.trim().eq_ignore_ascii_case("Connected: yes"))
        }
        _ => false,
    };

    if !connected {
        return ProbeReading {
            connected: false,
            rssi_dbm: None,
        };
    }

    let rssi_dbm = Command::new("hcitool")
        .args(["rssi", phone_mac])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let text = String::from_utf8_lossy(&o.stdout);
            text.split_whitespace().last()?.parse::<i32>().ok()
        });

    ProbeReading {
        connected: true,
        rssi_dbm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_cfg() -> PresenceConfig {
        PresenceConfig {
            phone_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            rssi_threshold: Some(-75),
            grace_secs: 15,
            pin_sha256: Some(hash_pin("1234")),
        }
    }

    #[test]
    fn unlocks_when_phone_in_range_and_locks_after_grace_period() {
        let cfg = test_cfg();
        let mut st = PresenceState::default();

        st.evaluate(
            ProbeReading {
                connected: true,
                rssi_dbm: Some(-55),
            },
            100,
            &cfg,
        );
        assert!(st.driver_present);
        assert!(!st.locked);

        // Brief disconnect within 15s grace period stays unlocked
        st.evaluate(
            ProbeReading {
                connected: false,
                rssi_dbm: None,
            },
            110,
            &cfg,
        );
        assert!(!st.driver_present);
        assert!(!st.locked);

        // Past grace period -> locked
        st.evaluate(
            ProbeReading {
                connected: false,
                rssi_dbm: None,
            },
            125,
            &cfg,
        );
        assert!(st.locked);
    }

    #[test]
    fn rssi_below_threshold_triggers_lock_after_grace() {
        let cfg = test_cfg();
        let mut st = PresenceState::default();
        st.evaluate(
            ProbeReading {
                connected: true,
                rssi_dbm: Some(-50),
            },
            10,
            &cfg,
        );
        assert!(!st.locked);

        st.evaluate(
            ProbeReading {
                connected: true,
                rssi_dbm: Some(-85),
            },
            20,
            &cfg,
        );
        assert!(!st.locked);

        st.evaluate(
            ProbeReading {
                connected: true,
                rssi_dbm: Some(-85),
            },
            35,
            &cfg,
        );
        assert!(st.locked);
    }

    #[test]
    fn pin_unlock_works_when_phone_absent() {
        let cfg = test_cfg();
        let mut st = PresenceState::default();
        assert!(!st.unlock_with_pin("0000", &cfg));
        assert!(st.locked);
        assert!(st.unlock_with_pin("1234", &cfg));
        assert!(!st.locked);

        st.lock_now();
        assert!(st.locked);
    }

    #[test]
    fn parses_bluetoothctl_paired_devices() {
        let sample = "Device AA:BB:CC:DD:EE:FF Pixel 9 Pro\nDevice 11:22:33:44:55:66 Car Audio\n";
        let parsed = parse_bluetoothctl_devices(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], ("AA:BB:CC:DD:EE:FF".into(), "Pixel 9 Pro".into()));
        assert_eq!(parsed[1], ("11:22:33:44:55:66".into(), "Car Audio".into()));
    }
}
