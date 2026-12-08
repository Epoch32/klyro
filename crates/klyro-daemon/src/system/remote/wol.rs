use crate::system::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolDevice {
    pub id: String,
    pub name: String,
    pub mac: String,
    #[serde(default = "default_broadcast")]
    pub broadcast_ip: String,
    #[serde(default = "default_wol_port")]
    pub port: u16,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub last_woken_ms: u64,
}

fn default_broadcast() -> String {
    "255.255.255.255".to_string()
}

fn default_wol_port() -> u16 {
    9
}

pub fn parse_mac_bytes(raw: &str) -> Result<[u8; 6], String> {
    let cleaned = raw.trim().replace('-', ":");
    let parts: Vec<&str> = cleaned.split(':').collect();
    if parts.len() != 6 {
        return Err(format!("invalid MAC address '{raw}' (expected AA:BB:CC:DD:EE:FF)"));
    }
    let mut out = [0u8; 6];
    for (idx, part) in parts.iter().enumerate() {
        if part.len() != 2 {
            return Err(format!("invalid MAC byte '{part}'"));
        }
        out[idx] = u8::from_str_radix(part, 16)
            .map_err(|_| format!("invalid hex in MAC address '{raw}'"))?;
    }
    Ok(out)
}

pub fn format_mac(bytes: &[u8; 6]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn build_magic_packet(mac: &[u8; 6]) -> [u8; 102] {
    let mut pkt = [0u8; 102];
    pkt[..6].fill(0xFF);
    for i in 0..16 {
        let start = 6 + i * 6;
        pkt[start..start + 6].copy_from_slice(mac);
    }
    pkt
}

pub fn validate_wol_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("device id must be 1-40 lowercase chars [a-z0-9_-]".into());
    }
    Ok(s)
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("wol_devices.json")
}

pub fn load_wol_devices(data_dir: &Path) -> Vec<WolDevice> {
    let Ok(raw) = std::fs::read_to_string(store_path(data_dir)) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_wol_devices(data_dir: &Path, list: &[WolDevice]) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(store_path(data_dir), json).map_err(|e| e.to_string())
}

pub fn upsert_wol_device(data_dir: &Path, mut dev: WolDevice) -> Result<WolDevice, String> {
    dev.id = validate_wol_id(&dev.id)?;
    dev.name = if dev.name.trim().is_empty() {
        dev.id.clone()
    } else {
        dev.name.trim().to_string()
    };
    let mac_bytes = parse_mac_bytes(&dev.mac)?;
    dev.mac = format_mac(&mac_bytes);
    if dev.broadcast_ip.trim().is_empty() {
        dev.broadcast_ip = default_broadcast();
    } else {
        let _: std::net::Ipv4Addr = dev
            .broadcast_ip
            .trim()
            .parse()
            .map_err(|_| format!("invalid broadcast IPv4 '{}'", dev.broadcast_ip))?;
        dev.broadcast_ip = dev.broadcast_ip.trim().to_string();
    }
    if dev.port == 0 {
        dev.port = 9;
    }

    let mut list = load_wol_devices(data_dir);
    if let Some(existing) = list.iter_mut().find(|d| d.id == dev.id) {
        dev.last_woken_ms = existing.last_woken_ms;
        *existing = dev.clone();
    } else {
        list.push(dev.clone());
    }
    save_wol_devices(data_dir, &list)?;
    Ok(dev)
}

pub fn delete_wol_device(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid = validate_wol_id(id)?;
    let mut list = load_wol_devices(data_dir);
    let before = list.len();
    list.retain(|d| d.id != valid);
    if list.len() == before {
        return Err(format!("Wake-on-LAN device '{valid}' not found"));
    }
    save_wol_devices(data_dir, &list)?;
    Ok(format!("Removed Wake-on-LAN device '{valid}'"))
}

pub fn wake_wol_device(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid = validate_wol_id(id)?;
    let mut list = load_wol_devices(data_dir);
    let Some(dev) = list.iter_mut().find(|d| d.id == valid) else {
        return Err(format!("Wake-on-LAN device '{valid}' not found"));
    };
    let mac = parse_mac_bytes(&dev.mac)?;
    let packet = build_magic_packet(&mac);
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("UDP bind failed: {e}"))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("UDP broadcast enable failed: {e}"))?;
    let dest = format!("{}:{}", dev.broadcast_ip, dev.port);
    sock.send_to(&packet, &dest)
        .map_err(|e| format!("failed to send Wake-on-LAN packet to {dest}: {e}"))?;
    dev.last_woken_ms = now_unix_ms();
    let msg = format!("Sent wake packet to {} ({})", dev.name, dev.mac);
    save_wol_devices(data_dir, &list)?;
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_and_builds_102_byte_magic_packet() {
        let mac = parse_mac_bytes("aa-bb-cc-dd-ee-ff").unwrap();
        assert_eq!(format_mac(&mac), "AA:BB:CC:DD:EE:FF");
        let pkt = build_magic_packet(&mac);
        assert_eq!(&pkt[..6], &[0xFF; 6]);
        assert_eq!(&pkt[6..12], &mac);
        assert_eq!(&pkt[96..102], &mac);
        assert!(parse_mac_bytes("not-a-mac").is_err());
    }
}
