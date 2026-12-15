use serde::Serialize;
use std::fs;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    HomeWifi,
    BluetoothTether,
    Offline,
}

impl NetworkMode {
    pub fn is_metered(self) -> bool {
        matches!(self, Self::BluetoothTether)
    }

    pub fn allow_bulk_sync(self) -> bool {
        matches!(self, Self::HomeWifi)
    }
}

fn iface_up(name: &str) -> bool {
    let path = format!("/sys/class/net/{name}/operstate");
    fs::read_to_string(path)
        .map(|s| s.trim().eq_ignore_ascii_case("up"))
        .unwrap_or(false)
}

pub fn current_wifi_ssid(iface: &str) -> Option<String> {
    Command::new("iwgetid")
        .args([iface, "-r"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn detect_network_mode(home_ssids: &[String]) -> NetworkMode {
    if iface_up("wlan0") {
        let is_home = if home_ssids.is_empty() {
            true
        } else {
            current_wifi_ssid("wlan0")
                .map(|ssid| home_ssids.iter().any(|h| h == &ssid))
                .unwrap_or(false)
        };
        if is_home {
            return NetworkMode::HomeWifi;
        }
    }
    if iface_up("bnep0") {
        return NetworkMode::BluetoothTether;
    }
    NetworkMode::Offline
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_mode_metered_rules() {
        assert!(NetworkMode::BluetoothTether.is_metered());
        assert!(!NetworkMode::BluetoothTether.allow_bulk_sync());
        assert!(!NetworkMode::HomeWifi.is_metered());
        assert!(NetworkMode::HomeWifi.allow_bulk_sync());
        assert!(!NetworkMode::Offline.allow_bulk_sync());
    }
}
