use super::{RouterConfig, VpnExitGateway};
use crate::system::now_unix_ms;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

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

    if private_key.is_empty()
        || peer_public_key.is_empty()
        || endpoint.is_empty()
        || address.is_empty()
    {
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

/// Validates structural invariants of a `RouterConfig` before persisting or applying to the kernel.
pub fn validate_router_config(cfg: &RouterConfig) -> Result<(), String> {
    let mut bridges = BTreeSet::new();
    let mut vlan_tags = BTreeSet::new();
    for v in &cfg.vlans {
        validate_iface_name(&v.bridge_name)?;
        validate_ipv4_cidr(&v.cidr)?;
        if !bridges.insert(v.bridge_name.clone()) {
            return Err(format!("duplicate VLAN bridge '{}'", v.bridge_name));
        }
        if !v.parent_iface.trim().is_empty() {
            validate_iface_name(&v.parent_iface)?;
            if let Some(vid) = v.vlan_id {
                if !(1..=4094).contains(&vid) {
                    return Err(format!("VLAN ID {vid} out of range (1..=4094)"));
                }
                if !vlan_tags.insert((v.parent_iface.clone(), vid)) {
                    return Err(format!(
                        "duplicate VLAN ID {vid} on parent interface '{}'",
                        v.parent_iface
                    ));
                }
            }
        }
    }

    let gw_ids: BTreeSet<&str> = cfg.vpn_gateways.iter().map(|g| g.id.as_str()).collect();
    for pr in &cfg.policy_routes {
        validate_ipv4_cidr(&pr.source_cidr)?;
        if !gw_ids.contains(pr.gateway_id.as_str()) {
            return Err(format!(
                "policy route '{}' references unknown VPN gateway '{}'",
                pr.name, pr.gateway_id
            ));
        }
    }

    for r in &cfg.static_routes {
        validate_ipv4_cidr(&r.destination)?;
    }

    for d in &cfg.dhcp_reservations {
        validate_mac_addr(&d.mac)?;
        d.ip.trim()
            .parse::<Ipv4Addr>()
            .map_err(|_| format!("invalid DHCP reservation IP '{}'", d.ip))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::TaskHub;
    use crate::system::router::{PolicyRouteRule, RouterManager, VlanBridgeConfig};
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_vlan(id: &str, bridge: &str, cidr: &str) -> VlanBridgeConfig {
        VlanBridgeConfig {
            id: id.into(),
            name: id.into(),
            bridge_name: bridge.into(),
            parent_iface: String::new(),
            vlan_id: None,
            cidr: cidr.into(),
            zone: "lan".into(),
            nat_masquerade: true,
            dhcp_enabled: false,
            dhcp_range_start: String::new(),
            dhcp_range_end: String::new(),
            dhcp_lease_time: "12h".into(),
            enabled: true,
        }
    }

    #[tokio::test]
    async fn mutate_and_apply_rolls_back_memory_disk_and_kernel_on_failure() {
        let dir = std::env::temp_dir().join(format!(
            "klyro-router-rollback-{}",
            crate::system::now_unix_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mgr = RouterManager::new(&dir);
        let tasks = TaskHub::new();

        mgr.mutate_and_apply_with(
            &tasks,
            "add vlan10",
            |cfg| {
                cfg.vlans.push(test_vlan("v10", "br-vlan10", "10.42.10.1/24"));
                Ok(())
            },
            |_| Box::pin(async { Ok(()) }),
        )
        .await
        .unwrap();
        assert_eq!(mgr.config().vlans.len(), 1);
        let on_disk_before = fs::read_to_string(dir.join("router.json")).unwrap();
        assert!(on_disk_before.contains("br-vlan10"));

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_cl = calls.clone();
        let err = mgr
            .mutate_and_apply_with(
                &tasks,
                "add broken vlan20",
                |cfg| {
                    cfg.vlans.push(test_vlan("v20", "br-vlan20", "10.42.20.1/24"));
                    Ok(())
                },
                move |cfg| {
                    let n = calls_cl.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move {
                        if n == 0 {
                            assert_eq!(cfg.vlans.len(), 2);
                            Err("simulated nft apply failure".into())
                        } else {
                            assert_eq!(cfg.vlans.len(), 1);
                            assert_eq!(cfg.vlans[0].bridge_name, "br-vlan10");
                            Ok(())
                        }
                    })
                },
            )
            .await
            .unwrap_err();
        assert!(err.contains("simulated nft apply failure"));
        assert_eq!(calls.load(Ordering::SeqCst), 2, "expected rollback re-apply");
        assert_eq!(mgr.config().vlans.len(), 1, "in-memory config must stay rolled back");
        let on_disk_after = fs::read_to_string(dir.join("router.json")).unwrap();
        assert!(!on_disk_after.contains("br-vlan20"), "router.json must not contain failed mutation");
        assert!(on_disk_after.contains("br-vlan10"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_router_config_rejects_duplicate_bridges_and_dangling_gateways() {
        let mut cfg = RouterConfig::default();
        cfg.vlans.push(test_vlan("v1", "br-vlan10", "10.42.10.1/24"));
        cfg.vlans.push(test_vlan("v2", "br-vlan10", "10.42.20.1/24"));
        assert!(validate_router_config(&cfg).unwrap_err().contains("duplicate VLAN bridge"));

        cfg.vlans.pop();
        cfg.policy_routes.push(PolicyRouteRule {
            id: "pr1".into(),
            name: "bad-pbr".into(),
            source_cidr: "10.42.10.0/24".into(),
            gateway_id: "missing-gw".into(),
            kill_switch: true,
            priority: 1000,
            enabled: true,
        });
        assert!(validate_router_config(&cfg).unwrap_err().contains("unknown VPN gateway"));
    }
}
