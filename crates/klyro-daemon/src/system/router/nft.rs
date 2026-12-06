use super::{RouterConfig, VpnExitGateway, detect_default_wan_iface};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

/// Returns all interface names belonging to a zone (explicit zone interfaces + enabled VLAN bridges
/// assigned to that zone + enabled VPN exit gateways for the `"vpn"` zone).
pub fn resolve_zone_interfaces(cfg: &RouterConfig, zone_id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(z) = cfg.zones.iter().find(|z| z.id == zone_id) {
        for iface in &z.interfaces {
            let trimmed = iface.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                out.push(trimmed.to_string());
            }
        }
    }
    for v in cfg.vlans.iter().filter(|v| v.enabled && v.zone == zone_id) {
        if seen.insert(v.bridge_name.clone()) {
            out.push(v.bridge_name.clone());
        }
    }
    if zone_id == "vpn" {
        for gw in cfg.vpn_gateways.iter().filter(|g| g.enabled) {
            if seen.insert(gw.interface.clone()) {
                out.push(gw.interface.clone());
            }
        }
    }
    out
}

/// Converts a host IPv4 CIDR (e.g. `10.42.20.1/24`) to its masked network CIDR (`10.42.20.0/24`).
pub fn cidr_to_network(cidr: &str) -> String {
    let Some((ip_str, pfx_str)) = cidr.trim().split_once('/') else {
        return cidr.trim().to_string();
    };
    let (Ok(ip), Ok(pfx)) = (ip_str.parse::<Ipv4Addr>(), pfx_str.parse::<u8>()) else {
        return cidr.trim().to_string();
    };
    if pfx > 32 {
        return cidr.trim().to_string();
    }
    let mask = if pfx == 0 { 0u32 } else { !0u32 << (32 - pfx) };
    let net = Ipv4Addr::from(u32::from(ip) & mask);
    format!("{net}/{pfx}")
}

fn format_iface_set(ifaces: &[String]) -> String {
    if ifaces.len() == 1 {
        format!("\"{}\"", ifaces[0])
    } else {
        let joined = ifaces
            .iter()
            .map(|i| format!("\"{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{{ {joined} }}")
    }
}

/// Renders an outbound WireGuard exit gateway config with a dedicated routing table (`100..=249`)
/// so bringing it up never alters the host's main default route.
pub fn render_wg_exit_conf(gw: &VpnExitGateway) -> String {
    let mut out = String::new();
    out.push_str("# Managed by Klyro Native Router — do not edit manually\n");
    out.push_str("[Interface]\n");
    out.push_str(&format!("PrivateKey = {}\n", gw.private_key));
    out.push_str(&format!("Address = {}\n", gw.address));
    out.push_str(&format!("Table = {}\n", gw.table_id));
    if let Some(mtu) = gw.mtu {
        out.push_str(&format!("MTU = {mtu}\n"));
    }
    out.push('\n');
    out.push_str("[Peer]\n");
    out.push_str(&format!("PublicKey = {}\n", gw.peer_public_key));
    if !gw.preshared_key.trim().is_empty() {
        out.push_str(&format!("PresharedKey = {}\n", gw.preshared_key.trim()));
    }
    out.push_str(&format!("Endpoint = {}\n", gw.endpoint));
    out.push_str("AllowedIPs = 0.0.0.0/0\n");
    out.push_str("PersistentKeepalive = 25\n");
    out
}

/// Renders isolated `table inet klyro_router` (forward hook priority 5) and `table ip klyro_router_nat`
/// (postrouting priority 105) nftables script. Never touches `klyro_fw` input lockout guards.
pub fn render_router_nft(cfg: &RouterConfig) -> String {
    let mut out = String::new();
    let wan_ifaces = {
        let mut w = resolve_zone_interfaces(cfg, "wan");
        if w.is_empty()
            && let Some(def) = detect_default_wan_iface()
        {
            w.push(def);
        }
        w
    };

    let mut forward_lines: Vec<String> = Vec::new();

    // 1. PBR Kill-Switches take highest priority: block WAN egress if the VPN tunnel drops.
    for pr in cfg.policy_routes.iter().filter(|r| r.enabled && r.kill_switch) {
        if !wan_ifaces.is_empty() {
            let wan_expr = format_iface_set(&wan_ifaces);
            forward_lines.push(format!(
                "ip saddr {} oifname {} drop comment \"klyro-pbr-killswitch:{}\"",
                pr.source_cidr,
                wan_expr,
                sanitize_comment(&pr.id)
            ));
        }
    }

    // 2. Zone-based firewall rules: specific port/protocol rules first, then wildcard zone rules.
    let mut active_policies: Vec<_> = cfg.zone_policies.iter().filter(|r| r.enabled).collect();
    active_policies.sort_by_key(|r| {
        let is_wildcard = r.port.trim().is_empty() && r.protocol == "any";
        (is_wildcard as u8, r.id.clone())
    });

    for rule in active_policies {
        let src_ifs = resolve_zone_interfaces(cfg, &rule.from_zone);
        let dst_ifs = resolve_zone_interfaces(cfg, &rule.to_zone);
        if src_ifs.is_empty() || dst_ifs.is_empty() {
            continue;
        }
        let iif = format_iface_set(&src_ifs);
        let oif = format_iface_set(&dst_ifs);
        let match_prefix = format!("iifname {iif} oifname {oif}");

        match rule.action.as_str() {
            "established_only" => {
                forward_lines.push(format!(
                    "{match_prefix} ct state established,related accept"
                ));
                append_proto_port_lines(
                    &mut forward_lines,
                    &match_prefix,
                    &rule.protocol,
                    &rule.port,
                    "drop",
                );
            }
            "drop" => {
                append_proto_port_lines(
                    &mut forward_lines,
                    &match_prefix,
                    &rule.protocol,
                    &rule.port,
                    "drop",
                );
            }
            _ => {
                append_proto_port_lines(
                    &mut forward_lines,
                    &match_prefix,
                    &rule.protocol,
                    &rule.port,
                    "accept",
                );
            }
        }
    }

    if !forward_lines.is_empty() {
        out.push_str("add table inet klyro_router\n");
        out.push_str("flush table inet klyro_router\n");
        out.push_str("table inet klyro_router {\n");
        out.push_str("  chain forward {\n");
        out.push_str("    type filter hook forward priority 5; policy accept;\n");
        for line in &forward_lines {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("  }\n");
        out.push_str("}\n");
    } else {
        out.push_str("add table inet klyro_router\n");
        out.push_str("delete table inet klyro_router\n");
    }

    // 3. NAT masquerade for VLAN bridges (egress to WAN) and outbound WireGuard exit gateways.
    let mut nat_lines: Vec<String> = Vec::new();
    for v in cfg.vlans.iter().filter(|v| v.enabled && v.nat_masquerade) {
        let net = cidr_to_network(&v.cidr);
        if !wan_ifaces.is_empty() {
            let wan_expr = format_iface_set(&wan_ifaces);
            nat_lines.push(format!("ip saddr {net} oifname {wan_expr} masquerade"));
        } else {
            nat_lines.push(format!(
                "ip saddr {net} oifname != \"{}\" masquerade",
                v.bridge_name
            ));
        }
    }
    for gw in cfg.vpn_gateways.iter().filter(|g| g.enabled) {
        nat_lines.push(format!("oifname \"{}\" masquerade", gw.interface));
    }

    if !nat_lines.is_empty() {
        out.push_str("add table ip klyro_router_nat\n");
        out.push_str("flush table ip klyro_router_nat\n");
        out.push_str("table ip klyro_router_nat {\n");
        out.push_str("  chain postrouting {\n");
        out.push_str("    type nat hook postrouting priority 105; policy accept;\n");
        for line in &nat_lines {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("  }\n");
        out.push_str("}\n");
    } else {
        out.push_str("add table ip klyro_router_nat\n");
        out.push_str("delete table ip klyro_router_nat\n");
    }

    out
}

fn append_proto_port_lines(
    out: &mut Vec<String>,
    prefix: &str,
    protocol: &str,
    port: &str,
    verdict: &str,
) {
    let port = port.trim();
    match protocol {
        "any" if port.is_empty() => out.push(format!("{prefix} {verdict}")),
        "icmp" => out.push(format!("{prefix} ip protocol icmp {verdict}")),
        "both" | "any" => {
            for p in ["tcp", "udp"] {
                if port.is_empty() {
                    out.push(format!("{prefix} meta l4proto {p} {verdict}"));
                } else {
                    out.push(format!("{prefix} {p} dport {port} {verdict}"));
                }
            }
        }
        "tcp" | "udp" => {
            if port.is_empty() {
                out.push(format!("{prefix} meta l4proto {protocol} {verdict}"));
            } else {
                out.push(format!("{prefix} {protocol} dport {port} {verdict}"));
            }
        }
        _ => out.push(format!("{prefix} {verdict}")),
    }
}

fn sanitize_comment(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::router::{
        PolicyRouteRule, VlanBridgeConfig, ZonePolicyRule, parse_wg_client_conf,
    };

    #[test]
    fn parses_mullvad_wg_conf_and_renders_dedicated_table() {
        let raw = r#"
[Interface]
PrivateKey = cPrivateKeyExample1234567890=
Address = 10.64.12.34/32, fc00:bbbb::1/128
DNS = 10.64.0.1
MTU = 1420

[Peer]
PublicKey = pPublicKeyExample1234567890=
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 198.51.100.42:51820
"#;
        let gw = parse_wg_client_conf("Mullvad US", "wg-exit-0", 100, raw).expect("parse wg");
        assert_eq!(gw.address, "10.64.12.34/32");
        assert_eq!(gw.table_id, 100);
        assert_eq!(gw.mtu, Some(1420));

        let rendered = render_wg_exit_conf(&gw);
        assert!(rendered.contains("Table = 100\n"));
        assert!(rendered.contains("AllowedIPs = 0.0.0.0/0\n"));
        assert!(rendered.contains("PersistentKeepalive = 25\n"));
    }

    #[test]
    fn renders_zone_matrix_port_exception_and_pbr_killswitch() {
        let mut cfg = RouterConfig::default();
        if let Some(wan) = cfg.zones.iter_mut().find(|z| z.id == "wan") {
            wan.interfaces = vec!["eth0".into()];
        }
        cfg.vlans.push(VlanBridgeConfig {
            id: "vlan-20".into(),
            name: "DMZ Apps".into(),
            bridge_name: "br-dmz".into(),
            parent_iface: "eth0".into(),
            vlan_id: Some(20),
            cidr: "10.42.20.1/24".into(),
            zone: "dmz".into(),
            nat_masquerade: true,
            dhcp_enabled: false,
            dhcp_range_start: String::new(),
            dhcp_range_end: String::new(),
            dhcp_lease_time: "12h".into(),
            enabled: true,
        });
        cfg.zone_policies.push(ZonePolicyRule {
            id: "z-drop".into(),
            from_zone: "dmz".into(),
            to_zone: "lan".into(),
            action: "established_only".into(),
            protocol: "any".into(),
            port: String::new(),
            comment: "Isolate DMZ from LAN".into(),
            enabled: true,
        });
        cfg.zone_policies.push(ZonePolicyRule {
            id: "z-pg".into(),
            from_zone: "dmz".into(),
            to_zone: "lan".into(),
            action: "allow".into(),
            protocol: "tcp".into(),
            port: "5432".into(),
            comment: "Allow Postgres".into(),
            enabled: true,
        });
        cfg.vpn_gateways.push(VpnExitGateway {
            id: "gw-1".into(),
            name: "Mullvad".into(),
            interface: "wg-exit-0".into(),
            table_id: 100,
            address: "10.64.0.2/32".into(),
            private_key: "priv".into(),
            peer_public_key: "pub".into(),
            preshared_key: String::new(),
            endpoint: "198.51.100.10:51820".into(),
            dns: String::new(),
            mtu: None,
            enabled: true,
        });
        cfg.policy_routes.push(PolicyRouteRule {
            id: "pbr-1".into(),
            name: "Lab via Mullvad".into(),
            source_cidr: "10.42.40.0/24".into(),
            gateway_id: "gw-1".into(),
            kill_switch: true,
            priority: 1000,
            enabled: true,
        });

        let nft = render_router_nft(&cfg);
        assert!(nft.contains("table inet klyro_router"));
        assert!(nft.contains("ip saddr 10.42.40.0/24 oifname \"eth0\" drop"));
        let pg_pos = nft
            .find("iifname \"br-dmz\" oifname \"nxbr0\" tcp dport 5432 accept")
            .expect("pg rule");
        let drop_pos = nft
            .find("iifname \"br-dmz\" oifname \"nxbr0\" drop")
            .expect("drop rule");
        assert!(pg_pos < drop_pos, "port exception must appear before wildcard drop");
        assert!(nft.contains("ip saddr 10.42.20.0/24 oifname \"eth0\" masquerade"));
        assert!(nft.contains("oifname \"wg-exit-0\" masquerade"));
    }
}
