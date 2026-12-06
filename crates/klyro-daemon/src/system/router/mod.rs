//! Native Linux router engine: 802.1Q VLANs & isolated bridges, zone-based nftables firewall
//! matrix, static L3 routes, outbound WireGuard VPN exit gateways, and policy-based routing (PBR).

pub mod apply;
pub mod diagnostics;
pub mod nft;
pub mod qos;

use crate::system::{TaskHub, now_unix_ms};
use klyro_sdn::{ExtraDhcpSubnet, StaticDhcpLease};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VlanBridgeConfig {
    pub id: String,
    pub name: String,
    pub bridge_name: String,
    #[serde(default)]
    pub parent_iface: String, // empty => isolated internal bridge; set => 802.1Q VLAN trunk
    #[serde(default)]
    pub vlan_id: Option<u16>,
    pub cidr: String, // e.g. "10.42.20.1/24"
    pub zone: String,
    #[serde(default = "default_true")]
    pub nat_masquerade: bool,
    #[serde(default)]
    pub dhcp_enabled: bool,
    #[serde(default)]
    pub dhcp_range_start: String,
    #[serde(default)]
    pub dhcp_range_end: String,
    #[serde(default = "default_lease_time")]
    pub dhcp_lease_time: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DhcpReservation {
    pub id: String,
    pub mac: String,
    pub ip: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QosRule {
    pub id: String,
    pub interface: String,
    pub bandwidth_mbps: u32,
    #[serde(default = "default_diffserv")]
    pub diffserv: String, // "diffserv4" | "diffserv3" | "diffserv8" | "besteffort"
    #[serde(default = "default_true")]
    pub nat_aware: bool,
    #[serde(default)]
    pub wash: bool,
    #[serde(default)]
    pub ack_filter: bool,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QosRuleView {
    pub id: String,
    pub interface: String,
    pub bandwidth_mbps: u32,
    pub diffserv: String,
    pub nat_aware: bool,
    pub wash: bool,
    pub ack_filter: bool,
    pub comment: String,
    pub enabled: bool,
    pub active: bool,
    pub sent_bytes: u64,
    pub sent_packets: u64,
    pub dropped: u64,
    pub ecn_marked: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkZone {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub interfaces: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZonePolicyRule {
    pub id: String,
    pub from_zone: String,
    pub to_zone: String,
    pub action: String, // "allow" | "drop" | "established_only"
    #[serde(default = "default_any")]
    pub protocol: String, // "any" | "tcp" | "udp" | "both" | "icmp"
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticRouteEntry {
    pub id: String,
    pub destination: String, // e.g. "192.168.50.0/24"
    pub gateway: String,     // e.g. "10.42.10.2"
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub metric: Option<u32>,
    #[serde(default)]
    pub comment: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VpnExitGateway {
    pub id: String,
    pub name: String,
    pub interface: String, // e.g. "wg-exit-0"
    pub table_id: u32,     // 100..=249
    pub address: String,   // e.g. "10.64.0.2/32"
    pub private_key: String,
    pub peer_public_key: String,
    #[serde(default)]
    pub preshared_key: String,
    pub endpoint: String, // e.g. "198.51.100.10:51820"
    #[serde(default)]
    pub dns: String,
    #[serde(default)]
    pub mtu: Option<u16>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyRouteRule {
    pub id: String,
    pub name: String,
    pub source_cidr: String, // e.g. "10.42.40.0/24" or "10.88.0.15/32"
    pub gateway_id: String,  // references VpnExitGateway.id
    #[serde(default = "default_true")]
    pub kill_switch: bool,
    #[serde(default = "default_prio")]
    pub priority: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouterConfig {
    #[serde(default)]
    pub vlans: Vec<VlanBridgeConfig>,
    #[serde(default = "default_zones")]
    pub zones: Vec<NetworkZone>,
    #[serde(default)]
    pub zone_policies: Vec<ZonePolicyRule>,
    #[serde(default)]
    pub static_routes: Vec<StaticRouteEntry>,
    #[serde(default)]
    pub vpn_gateways: Vec<VpnExitGateway>,
    #[serde(default)]
    pub policy_routes: Vec<PolicyRouteRule>,
    #[serde(default)]
    pub dhcp_reservations: Vec<DhcpReservation>,
    #[serde(default)]
    pub qos_rules: Vec<QosRule>,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            vlans: Vec::new(),
            zones: default_zones(),
            zone_policies: Vec::new(),
            static_routes: Vec::new(),
            vpn_gateways: Vec::new(),
            policy_routes: Vec::new(),
            dhcp_reservations: Vec::new(),
            qos_rules: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_any() -> String {
    "any".into()
}
fn default_prio() -> u32 {
    1000
}
fn default_lease_time() -> String {
    "12h".into()
}
fn default_diffserv() -> String {
    "diffserv4".into()
}

pub fn default_zones() -> Vec<NetworkZone> {
    let wan_ifaces = detect_default_wan_iface().into_iter().collect();
    vec![
        NetworkZone {
            id: "wan".into(),
            label: "WAN".into(),
            description: "Upstream internet uplink interfaces".into(),
            interfaces: wan_ifaces,
            builtin: true,
        },
        NetworkZone {
            id: "lan".into(),
            label: "LAN / Default SDN".into(),
            description: "Trusted internal SDN bridge".into(),
            interfaces: vec!["nxbr0".into()],
            builtin: true,
        },
        NetworkZone {
            id: "dmz".into(),
            label: "DMZ".into(),
            description: "Public-facing services isolated from LAN".into(),
            interfaces: Vec::new(),
            builtin: true,
        },
        NetworkZone {
            id: "lab".into(),
            label: "Lab / Untrusted".into(),
            description: "Sandboxed test or untrusted workloads".into(),
            interfaces: Vec::new(),
            builtin: true,
        },
        NetworkZone {
            id: "vpn".into(),
            label: "WireGuard VPN".into(),
            description: "Remote-access WireGuard peers".into(),
            interfaces: vec!["wg0".into()],
            builtin: true,
        },
    ]
}

pub fn detect_default_wan_iface() -> Option<String> {
    let raw = fs::read_to_string("/proc/net/route").ok()?;
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 2 && cols[1] == "00000000" {
            return Some(cols[0].to_string());
        }
    }
    None
}

#[derive(Debug, Clone, Serialize)]
pub struct VpnGatewayView {
    pub id: String,
    pub name: String,
    pub interface: String,
    pub table_id: u32,
    pub address: String,
    pub peer_public_key: String,
    pub endpoint: String,
    pub dns: String,
    pub mtu: Option<u16>,
    pub enabled: bool,
    pub active: bool,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub latest_handshake_epoch: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouterSnapshot {
    pub vlans: Vec<VlanBridgeConfig>,
    pub zones: Vec<NetworkZone>,
    pub zone_policies: Vec<ZonePolicyRule>,
    pub static_routes: Vec<StaticRouteEntry>,
    pub vpn_gateways: Vec<VpnGatewayView>,
    pub policy_routes: Vec<PolicyRouteRule>,
    pub dhcp_reservations: Vec<DhcpReservation>,
    pub qos_rules: Vec<QosRuleView>,
    pub detected_wan_iface: Option<String>,
    pub kernel_routes: Vec<String>,
    pub kernel_rules: Vec<String>,
    pub rendered_nft: String,
    pub last_error: Option<String>,
}

/// Parses a standard WireGuard client `.conf` (Mullvad, ProtonVPN, IVPN, VPS) into a `VpnExitGateway`.
pub fn parse_wg_client_conf(
    name: &str,
    interface: &str,
    table_id: u32,
    raw: &str,
) -> Result<VpnExitGateway, String> {
    let mut section = "";
    let mut address = String::new();
    let mut private_key = String::new();
    let mut peer_public_key = String::new();
    let mut preshared_key = String::new();
    let mut endpoint = String::new();
    let mut dns = String::new();
    let mut mtu = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed.trim_matches(|c| c == '[' || c == ']').trim();
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match (section.to_ascii_lowercase().as_str(), key.as_str()) {
            ("interface", "address") => {
                // Take the first IPv4 CIDR if both IPv4 & IPv6 are listed
                let v4 = val
                    .split(',')
                    .map(str::trim)
                    .find(|p| p.contains('.'))
                    .unwrap_or(val);
                address = v4.to_string();
            }
            ("interface", "privatekey") => private_key = val.to_string(),
            ("interface", "dns") => dns = val.to_string(),
            ("interface", "mtu") => mtu = val.parse::<u16>().ok(),
            ("peer", "publickey") => peer_public_key = val.to_string(),
            ("peer", "presharedkey") => preshared_key = val.to_string(),
            ("peer", "endpoint") => endpoint = val.to_string(),
            _ => {}
        }
    }

    if private_key.is_empty() || peer_public_key.is_empty() || endpoint.is_empty() || address.is_empty() {
        return Err(
            "WireGuard config must include Interface Address, PrivateKey, Peer PublicKey, and Endpoint"
                .into(),
        );
    }

    let id = format!("wg-gw-{}", now_unix_ms());
    Ok(VpnExitGateway {
        id,
        name: if name.trim().is_empty() {
            endpoint.clone()
        } else {
            name.trim().to_string()
        },
        interface: interface.to_string(),
        table_id,
        address,
        private_key,
        peer_public_key,
        preshared_key,
        endpoint,
        dns,
        mtu,
        enabled: true,
    })
}

pub fn validate_ipv4_cidr(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let (ip_str, pfx_str) = s
        .split_once('/')
        .ok_or_else(|| format!("expected IPv4 CIDR like 10.42.20.1/24 (got '{s}')"))?;
    let ip: Ipv4Addr = ip_str
        .parse()
        .map_err(|_| format!("invalid IPv4 address '{ip_str}'"))?;
    let pfx: u8 = pfx_str
        .parse()
        .map_err(|_| format!("invalid CIDR prefix '/{pfx_str}'"))?;
    if pfx > 32 {
        return Err(format!("CIDR prefix '/{pfx}' exceeds /32"));
    }
    Ok(format!("{ip}/{pfx}"))
}

/// Converts a router bridge name (e.g. `br-vlan20`) into a valid `NetworkRef` (`sdn.br-vlan20`).
pub fn vlan_sdn_network_name(bridge_name: &str) -> String {
    let mut slug: String = bridge_name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if slug.is_empty() || !slug.as_bytes()[0].is_ascii_lowercase() {
        slug.insert(0, 'v');
    }
    format!("sdn.{slug}")
}

pub fn validate_mac_addr(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase().replace('-', ":");
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6
        || !parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("MAC address must look like aa:bb:cc:dd:ee:ff".into());
    }
    Ok(s)
}

pub fn validate_iface_name(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 15
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("interface name must be 1..=15 letters, digits, '-', '_', or '.'".into());
    }
    Ok(s.to_string())
}

#[derive(Clone)]
pub struct RouterManager {
    file_path: PathBuf,
    config: Arc<RwLock<RouterConfig>>,
    last_error: Arc<RwLock<Option<String>>>,
}

impl RouterManager {
    pub fn new(data_dir: &Path) -> Self {
        let file_path = data_dir.join("router.json");
        let mut loaded = fs::read_to_string(&file_path)
            .ok()
            .and_then(|s| serde_json::from_str::<RouterConfig>(&s).ok())
            .unwrap_or_default();
        if loaded.zones.is_empty() {
            loaded.zones = default_zones();
        }
        Self {
            file_path,
            config: Arc::new(RwLock::new(loaded)),
            last_error: Arc::new(RwLock::new(None)),
        }
    }

    pub fn config(&self) -> RouterConfig {
        self.config.read().expect("router read").clone()
    }

    pub fn has_active_config(&self) -> bool {
        let cfg = self.config();
        !cfg.vlans.is_empty()
            || !cfg.zone_policies.is_empty()
            || !cfg.static_routes.is_empty()
            || !cfg.vpn_gateways.is_empty()
            || !cfg.policy_routes.is_empty()
            || !cfg.qos_rules.is_empty()
    }

    pub fn build_dnsmasq_dhcp(&self) -> (Vec<ExtraDhcpSubnet>, Vec<StaticDhcpLease>) {
        let cfg = self.config();
        let mut subnets = Vec::new();
        for v in cfg.vlans.iter().filter(|v| v.enabled && v.dhcp_enabled) {
            if let Some((ip_s, pfx_s)) = v.cidr.split_once('/')
                && let (Ok(gw), Ok(pfx)) = (ip_s.parse::<Ipv4Addr>(), pfx_s.parse::<u8>())
            {
                subnets.push(ExtraDhcpSubnet {
                    bridge: v.bridge_name.clone(),
                    gateway: gw,
                    prefix_len: pfx,
                    range_start: v.dhcp_range_start.trim().parse().ok(),
                    range_end: v.dhcp_range_end.trim().parse().ok(),
                    lease_time: v.dhcp_lease_time.clone(),
                });
            }
        }
        let mut leases = Vec::new();
        for r in &cfg.dhcp_reservations {
            if let Ok(ip) = r.ip.trim().parse::<Ipv4Addr>() {
                leases.push(StaticDhcpLease {
                    mac: r.mac.clone(),
                    ip,
                    hostname: r.hostname.clone(),
                });
            }
        }
        (subnets, leases)
    }

    pub async fn reconcile_on_boot(&self) {
        let cfg = self.config();
        if let Err(e) = apply::reconcile_router(&cfg).await {
            tracing::warn!("router boot reconcile failed: {e}");
            *self.last_error.write().expect("router err") = Some(e);
        }
    }

    pub async fn snapshot(&self) -> RouterSnapshot {
        let cfg = self.config();
        let last_error = self.last_error.read().expect("router err").clone();
        let vpn_gateways = apply::probe_vpn_gateways(&cfg.vpn_gateways).await;
        let qos_rules = qos::probe_qos_stats(&cfg.qos_rules).await;
        let kernel_routes = apply::probe_kernel_routes().await;
        let kernel_rules = apply::probe_kernel_rules().await;
        let rendered_nft = nft::render_router_nft(&cfg);
        RouterSnapshot {
            vlans: cfg.vlans,
            zones: cfg.zones,
            zone_policies: cfg.zone_policies,
            static_routes: cfg.static_routes,
            vpn_gateways,
            policy_routes: cfg.policy_routes,
            dhcp_reservations: cfg.dhcp_reservations,
            qos_rules,
            detected_wan_iface: detect_default_wan_iface(),
            kernel_routes,
            kernel_rules,
            rendered_nft,
            last_error,
        }
    }

    pub async fn mutate_and_apply<F>(
        &self,
        tasks: &TaskHub,
        summary: &str,
        f: F,
    ) -> Result<RouterSnapshot, String>
    where
        F: FnOnce(&mut RouterConfig) -> Result<(), String>,
    {
        let prev = self.config();
        let next = {
            let mut g = self.config.write().expect("router write");
            f(&mut g)?;
            g.clone()
        };
        if let Err(e) = self.save_config(&next) {
            *self.config.write().expect("router rollback") = prev;
            return Err(e);
        }
        let apply_res = apply::reconcile_router(&next).await;
        match apply_res {
            Ok(()) => {
                *self.last_error.write().expect("router err") = None;
                tasks.record_instant("router.apply", summary, "router", true, summary);
                tasks.notify_state_changed("networking");
                Ok(self.snapshot().await)
            }
            Err(e) => {
                *self.last_error.write().expect("router err") = Some(e.clone());
                tasks.record_instant("router.apply", summary, "router", false, &e);
                tasks.notify_state_changed("networking");
                Err(e)
            }
        }
    }

    fn save_config(&self, cfg: &RouterConfig) -> Result<(), String> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir router dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        let tmp = self.file_path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write router.json: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &self.file_path).map_err(|e| format!("rename router.json: {e}"))?;
        Ok(())
    }
}
