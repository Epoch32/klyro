//! Declarative `systemd-networkd` persistence for Klyro bridges, 802.1Q VLANs,
//! static routes, PBR `[RoutingPolicyRule]` entries, and WireGuard interfaces.

use super::{PolicyRouteRule, RouterConfig, StaticRouteEntry, VlanBridgeConfig};
use crate::system::wireguard::WireGuardConfig;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use tokio::process::Command;

pub const NETWORKD_DIR: &str = "/etc/systemd/network";
pub const ROUTER_PREFIX: &str = "50-klyro-router-";
pub const WG_PREFIX: &str = "50-klyro-wg-";

fn vlan_subif_name(parent: &str, vlan_id: u16) -> String {
    let candidate = format!("{parent}.{vlan_id}");
    if candidate.len() <= 15 {
        candidate
    } else {
        format!("vlan{vlan_id}")
    }
}

pub fn render_bridge_netdev(v: &VlanBridgeConfig) -> String {
    format!(
        "[NetDev]\nName={}\nKind=bridge\nDescription=Klyro Router Bridge {}\n",
        v.bridge_name, v.name
    )
}

pub fn render_vlan_netdev(subif: &str, vlan_id: u16) -> String {
    format!("[NetDev]\nName={subif}\nKind=vlan\n\n[VLAN]\nId={vlan_id}\n")
}

pub fn render_vlan_member_network(subif: &str, bridge: &str) -> String {
    format!("[Match]\nName={subif}\n\n[Network]\nBridge={bridge}\n")
}

pub fn render_bridge_network(
    v: &VlanBridgeConfig,
    routes: &[&StaticRouteEntry],
    pbr_rules: &[(&PolicyRouteRule, u32)],
    attach_global_pbr: bool,
) -> String {
    let mut out = format!(
        "[Match]\nName={}\n\n[Network]\nAddress={}\nIPv4Forwarding=yes\nConfigureWithoutCarrier=yes\n",
        v.bridge_name, v.cidr
    );
    for r in routes {
        out.push_str("\n[Route]\n");
        out.push_str(&format!("Destination={}\n", r.destination));
        out.push_str(&format!("Gateway={}\n", r.gateway));
        if let Some(m) = r.metric {
            out.push_str(&format!("Metric={m}\n"));
        }
        out.push_str("Protocol=42\n");
    }
    if attach_global_pbr && !pbr_rules.is_empty() {
        out.push_str(
            "\n[RoutingPolicyRule]\nSuppressPrefixLength=0\nTable=main\nPriority=500\n",
        );
        for (pr, table_id) in pbr_rules {
            out.push_str(&format!(
                "\n[RoutingPolicyRule]\nFrom={}\nTable={table_id}\nPriority={}\n",
                pr.source_cidr, pr.priority
            ));
        }
    }
    out
}

pub fn render_wg_netdev(cfg: &WireGuardConfig, key_path: &Path) -> String {
    let mut out = format!(
        "[NetDev]\nName={}\nKind=wireguard\nDescription=Klyro WireGuard VPN\n\n\
         [WireGuard]\nListenPort={}\nPrivateKeyFile={}\n",
        cfg.interface,
        cfg.listen_port,
        key_path.display()
    );
    for p in cfg.peers.iter().filter(|p| p.enabled) {
        out.push_str(&format!(
            "\n[WireGuardPeer]\nPublicKey={}\n",
            p.public_key
        ));
        if let Some(ref psk) = p.preshared_key
            && !psk.is_empty()
        {
            out.push_str(&format!("PresharedKey={psk}\n"));
        }
        out.push_str(&format!("AllowedIPs={}/32\n", p.assigned_ip));
    }
    out
}

pub fn render_wg_network(cfg: &WireGuardConfig) -> String {
    format!(
        "[Match]\nName={}\n\n[Network]\nAddress={}/24\nIPv4Forwarding=yes\n",
        cfg.interface, cfg.server_ip
    )
}

fn write_atomic_with_mode(path: &Path, contents: &str, mode: u32) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, contents).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

fn prune_stale_files(dir: &Path, prefix: &str, keep: &BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(prefix) && !keep.contains(&name) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Writes router `.netdev`/`.network` units into `dir` and removes stale Klyro router files.
pub fn write_router_networkd_files(dir: &Path, cfg: &RouterConfig) -> Result<bool, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut keep = BTreeSet::new();
    let enabled_vlans: Vec<&VlanBridgeConfig> = cfg.vlans.iter().filter(|v| v.enabled).collect();
    let enabled_routes: Vec<&StaticRouteEntry> =
        cfg.static_routes.iter().filter(|r| r.enabled).collect();
    let active_pbr: Vec<(&PolicyRouteRule, u32)> = cfg
        .policy_routes
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|pr| {
            let gw = cfg
                .vpn_gateways
                .iter()
                .find(|g| g.id == pr.gateway_id && g.enabled)?;
            Some((pr, gw.table_id))
        })
        .collect();

    for (idx, v) in enabled_vlans.iter().enumerate() {
        let netdev_name = format!("{ROUTER_PREFIX}{}.netdev", v.bridge_name);
        write_atomic_with_mode(&dir.join(&netdev_name), &render_bridge_netdev(v), 0o644)?;
        keep.insert(netdev_name);

        if !v.parent_iface.trim().is_empty()
            && let Some(vid) = v.vlan_id
        {
            let subif = vlan_subif_name(v.parent_iface.trim(), vid);
            let vlan_nd = format!("{ROUTER_PREFIX}{subif}.netdev");
            write_atomic_with_mode(&dir.join(&vlan_nd), &render_vlan_netdev(&subif, vid), 0o644)?;
            keep.insert(vlan_nd);

            let vlan_nw = format!("{ROUTER_PREFIX}{subif}.network");
            write_atomic_with_mode(
                &dir.join(&vlan_nw),
                &render_vlan_member_network(&subif, &v.bridge_name),
                0o644,
            )?;
            keep.insert(vlan_nw);
        }

        let matching_routes: Vec<&StaticRouteEntry> = enabled_routes
            .iter()
            .copied()
            .filter(|r| r.interface.trim() == v.bridge_name)
            .collect();
        let net_name = format!("{ROUTER_PREFIX}{}.network", v.bridge_name);
        write_atomic_with_mode(
            &dir.join(&net_name),
            &render_bridge_network(v, &matching_routes, &active_pbr, idx == 0),
            0o644,
        )?;
        keep.insert(net_name);
    }

    prune_stale_files(dir, ROUTER_PREFIX, &keep);
    Ok(!keep.is_empty())
}

/// Writes WireGuard `.netdev`/`.network` units into `dir` and removes stale Klyro WG files.
pub fn write_wg_networkd_files(
    dir: &Path,
    cfg: &WireGuardConfig,
    key_path: &Path,
) -> Result<bool, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut keep = BTreeSet::new();
    if cfg.enabled {
        let nd_name = format!("{WG_PREFIX}{}.netdev", cfg.interface);
        let nw_name = format!("{WG_PREFIX}{}.network", cfg.interface);
        write_atomic_with_mode(&dir.join(&nd_name), &render_wg_netdev(cfg, key_path), 0o640)?;
        write_atomic_with_mode(&dir.join(&nw_name), &render_wg_network(cfg), 0o644)?;
        keep.insert(nd_name);
        keep.insert(nw_name);
    }
    prune_stale_files(dir, WG_PREFIX, &keep);
    Ok(!keep.is_empty())
}

fn can_manage_networkd() -> bool {
    #[cfg(target_os = "linux")]
    {
        (unsafe { libc::geteuid() == 0 }) && Path::new(NETWORKD_DIR).is_dir()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

async fn reload_networkd_if_active() {
    let active = Command::new("systemctl")
        .args(["is-active", "--quiet", "systemd-networkd"])
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false);
    if active {
        let _ = Command::new("networkctl").arg("reload").status().await;
    }
}

pub async fn sync_router_networkd(cfg: &RouterConfig) {
    if !can_manage_networkd() {
        return;
    }
    let needs_fwd = cfg.vlans.iter().any(|v| v.enabled)
        || cfg.static_routes.iter().any(|r| r.enabled)
        || cfg.vpn_gateways.iter().any(|g| g.enabled)
        || cfg.policy_routes.iter().any(|r| r.enabled);
    if needs_fwd && Path::new("/etc/sysctl.d").is_dir() {
        let _ = write_atomic_with_mode(
            Path::new("/etc/sysctl.d/99-klyro-forward.conf"),
            "# Managed by Klyro Router\nnet.ipv4.ip_forward = 1\n",
            0o644,
        );
    }
    if write_router_networkd_files(Path::new(NETWORKD_DIR), cfg).is_ok() {
        reload_networkd_if_active().await;
    }
}

pub async fn sync_wireguard_networkd(cfg: &WireGuardConfig, key_path: &Path) {
    if !can_manage_networkd() {
        return;
    }
    if write_wg_networkd_files(Path::new(NETWORKD_DIR), cfg, key_path).is_ok() {
        reload_networkd_if_active().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::wireguard::WireGuardPeer;

    #[test]
    fn renders_and_prunes_router_networkd_files() {
        let dir = std::env::temp_dir().join(format!("klyro-networkd-rtr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let cfg = RouterConfig {
            vlans: vec![VlanBridgeConfig {
                id: "v20".into(),
                name: "IoT".into(),
                bridge_name: "kbr20".into(),
                parent_iface: "eth0".into(),
                vlan_id: Some(20),
                cidr: "10.42.20.1/24".into(),
                zone: "iot".into(),
                nat_masquerade: true,
                dhcp_enabled: true,
                dhcp_range_start: String::new(),
                dhcp_range_end: String::new(),
                dhcp_lease_time: "12h".into(),
                enabled: true,
            }],
            static_routes: vec![StaticRouteEntry {
                id: "sr1".into(),
                destination: "192.168.50.0/24".into(),
                gateway: "10.42.20.2".into(),
                interface: "kbr20".into(),
                metric: Some(50),
                comment: String::new(),
                enabled: true,
            }],
            ..Default::default()
        };

        assert!(write_router_networkd_files(&dir, &cfg).unwrap());
        let net_txt = fs::read_to_string(dir.join("50-klyro-router-kbr20.network")).unwrap();
        assert!(net_txt.contains("Address=10.42.20.1/24"));
        assert!(net_txt.contains("Destination=192.168.50.0/24"));
        assert!(net_txt.contains("Metric=50"));
        assert!(dir.join("50-klyro-router-eth0.20.netdev").is_file());

        // Pruning when disabled removes all generated files
        assert!(!write_router_networkd_files(&dir, &RouterConfig::default()).unwrap());
        assert!(!dir.join("50-klyro-router-kbr20.network").exists());
        assert!(!dir.join("50-klyro-router-eth0.20.netdev").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_and_prunes_wireguard_networkd_files() {
        let dir = std::env::temp_dir().join(format!("klyro-networkd-wg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let cfg = WireGuardConfig {
            enabled: true,
            peers: vec![WireGuardPeer {
                id: "p1".into(),
                name: "laptop".into(),
                public_key: "PUBKEY==".into(),
                preshared_key: Some("PSK==".into()),
                assigned_ip: "10.89.0.2".into(),
                tunnel_mode: "split".into(),
                allowed_ips: vec!["10.88.0.0/16".into()],
                enabled: true,
                created_at_ms: 0,
            }],
            ..Default::default()
        };
        let key_path = Path::new("/var/lib/klyro/wireguard/server.key");
        assert!(write_wg_networkd_files(&dir, &cfg, key_path).unwrap());
        let nd = fs::read_to_string(dir.join("50-klyro-wg-wg0.netdev")).unwrap();
        assert!(nd.contains("Kind=wireguard"));
        assert!(nd.contains("PrivateKeyFile=/var/lib/klyro/wireguard/server.key"));
        assert!(nd.contains("PublicKey=PUBKEY=="));
        assert!(nd.contains("PresharedKey=PSK=="));
        assert!(nd.contains("AllowedIPs=10.89.0.2/32"));

        let disabled = WireGuardConfig::default();
        assert!(!write_wg_networkd_files(&dir, &disabled, key_path).unwrap());
        assert!(!dir.join("50-klyro-wg-wg0.netdev").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
