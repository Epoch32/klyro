use super::{LivePeerStats, WireGuardConfig, WireGuardPeer};
use crate::system::host::resolve_binary;
use crate::system::now_unix_ms;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

fn parse_ipv4_cidr(cidr: &str) -> Option<(u32, u8)> {
    let (ip_s, pref_s) = cidr.trim().split_once('/')?;
    let ip: Ipv4Addr = ip_s.parse().ok()?;
    let prefix: u8 = pref_s.parse().ok()?;
    if prefix > 32 {
        return None;
    }
    let mask = if prefix == 0 {
        0u32
    } else {
        !0u32 << (32 - prefix)
    };
    Some((u32::from(ip) & mask, prefix))
}

/// Returns true when every IPv4 address in `child` is contained within `parent`.
pub fn cidr_covered_by(child: &str, parent: &str) -> bool {
    let (Some((c_net, c_pref)), Some((p_net, p_pref))) =
        (parse_ipv4_cidr(child), parse_ipv4_cidr(parent))
    else {
        return child.trim() == parent.trim();
    };
    if p_pref > c_pref {
        return false;
    }
    let p_mask = if p_pref == 0 {
        0u32
    } else {
        !0u32 << (32 - p_pref)
    };
    (c_net & p_mask) == p_net
}

/// Computes the recommended Split-Tunnel `AllowedIPs` list: always covers the `10.88.0.0/16`
/// Nexus SDN supernet + the WireGuard VPN subnet + any custom SDN CIDRs outside that range.
pub fn compute_split_allowed_ips(wg_subnet: &str, sdn_cidrs: &[String]) -> Vec<String> {
    let mut out = vec!["10.88.0.0/16".to_string()];
    if !out.iter().any(|p| cidr_covered_by(wg_subnet, p)) {
        out.push(wg_subnet.to_string());
    }
    for cidr in sdn_cidrs {
        let trimmed = cidr.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|p| cidr_covered_by(trimmed, p)) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Returns any currently active split-tunnel CIDRs not covered by an existing peer's `AllowedIPs`.
pub fn missing_cidrs_for_peer(peer: &WireGuardPeer, current_split: &[String]) -> Vec<String> {
    if peer.tunnel_mode == "full" {
        return Vec::new();
    }
    let recorded: Vec<String> = if peer.allowed_ips.is_empty() {
        vec!["10.88.0.0/24".into(), "10.89.0.0/24".into()]
    } else {
        peer.allowed_ips.clone()
    };
    current_split
        .iter()
        .filter(|cidr| !recorded.iter().any(|have| cidr_covered_by(cidr, have)))
        .cloned()
        .collect()
}

pub fn render_server_wg_conf(cfg: &WireGuardConfig, private_key: &str) -> String {
    let mut out = format!(
        "[Interface]\nPrivateKey = {private_key}\nListenPort = {}\n",
        cfg.listen_port
    );
    for p in cfg.peers.iter().filter(|p| p.enabled) {
        out.push_str(&format!(
            "\n[Peer]\nPublicKey = {}\nAllowedIPs = {}/32\n",
            p.public_key, p.assigned_ip
        ));
        if let Some(ref psk) = p.preshared_key
            && !psk.is_empty()
        {
            out.push_str(&format!("PresharedKey = {psk}\n"));
        }
    }
    out
}

pub fn render_client_config(
    cfg: &WireGuardConfig,
    peer: &WireGuardPeer,
    peer_private_key: &str,
    allowed_ips: &[String],
) -> String {
    let allowed = if peer.tunnel_mode == "full" {
        "0.0.0.0/0, ::/0".to_string()
    } else if !allowed_ips.is_empty() {
        allowed_ips.join(", ")
    } else {
        format!("10.88.0.0/16, {}", cfg.subnet_cidr)
    };
    let mut out = format!(
        "[Interface]\nPrivateKey = {peer_private_key}\nAddress = {}/32\nDNS = {}\n\n[Peer]\nPublicKey = {}\n",
        peer.assigned_ip, cfg.dns_server, cfg.server_public_key
    );
    if let Some(ref psk) = peer.preshared_key
        && !psk.is_empty()
    {
        out.push_str(&format!("PresharedKey = {psk}\n"));
    }
    out.push_str(&format!(
        "Endpoint = {}:{}\nAllowedIPs = {allowed}\nPersistentKeepalive = 25\n",
        cfg.endpoint, cfg.listen_port
    ));
    out
}

pub(super) fn allocate_peer_ip(peers: &[WireGuardPeer]) -> Result<String, String> {
    for last in 2u8..=254 {
        let candidate = format!("10.89.0.{last}");
        if !peers.iter().any(|p| p.assigned_ip == candidate) {
            return Ok(candidate);
        }
    }
    Err("WireGuard subnet 10.89.0.0/24 is full (max 253 peers)".into())
}

pub(super) async fn generate_wg_keypair() -> Result<(String, String), String> {
    let wg_bin = resolve_binary("wg").ok_or_else(|| {
        "wireguard-tools (wg) is not installed — click 'Install WireGuard' first".to_string()
    })?;
    let out = Command::new(&wg_bin)
        .arg("genkey")
        .output()
        .await
        .map_err(|e| format!("wg genkey failed: {e}"))?;
    if !out.status.success() {
        return Err("wg genkey exited non-zero".into());
    }
    let priv_k = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let pub_k = derive_wg_pubkey(&priv_k).await?;
    Ok((priv_k, pub_k))
}

pub(super) async fn derive_wg_pubkey(priv_k: &str) -> Result<String, String> {
    let wg_bin = resolve_binary("wg").ok_or_else(|| "wg binary not found".to_string())?;
    let mut child = Command::new(&wg_bin)
        .arg("pubkey")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("wg pubkey failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(format!("{priv_k}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("wg pubkey exited non-zero".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub(super) async fn generate_wg_psk() -> Result<String, String> {
    let wg_bin = resolve_binary("wg").ok_or_else(|| "wg binary not found".to_string())?;
    let out = Command::new(&wg_bin)
        .arg("genpsk")
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("wg genpsk exited non-zero".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn parse_wg_dump(output: &str, now_sec: u64) -> BTreeMap<String, LivePeerStats> {
    let mut map = BTreeMap::new();
    for (idx, line) in output.lines().enumerate() {
        if idx == 0 {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        let pub_key = cols[0].trim().to_string();
        let remote = if cols[2] == "(none)" {
            String::new()
        } else {
            cols[2].to_string()
        };
        let handshake: u64 = cols[4].parse().unwrap_or(0);
        let rx: u64 = cols[5].parse().unwrap_or(0);
        let tx: u64 = cols[6].parse().unwrap_or(0);
        let online = handshake > 0 && now_sec.saturating_sub(handshake) < 180;
        map.insert(
            pub_key,
            LivePeerStats {
                latest_handshake_sec: handshake,
                rx_bytes: rx,
                tx_bytes: tx,
                remote_endpoint: remote,
                online,
            },
        );
    }
    map
}

pub(super) async fn read_wg_dump(interface: &str) -> BTreeMap<String, LivePeerStats> {
    let Some(wg_bin) = resolve_binary("wg") else {
        return BTreeMap::new();
    };
    let Ok(out) = Command::new(wg_bin)
        .args(["show", interface, "dump"])
        .output()
        .await
    else {
        return BTreeMap::new();
    };
    if !out.status.success() {
        return BTreeMap::new();
    }
    let now_sec = now_unix_ms() / 1000;
    parse_wg_dump(&String::from_utf8_lossy(&out.stdout), now_sec)
}

pub(super) async fn apply_wg_nft_tables(cfg: &WireGuardConfig) -> Result<(), String> {
    let Some(nft) = resolve_binary("nft") else {
        return Ok(());
    };
    let script = format!(
        "add table inet nexus_wg\nflush table inet nexus_wg\ntable inet nexus_wg {{\n  chain input {{\n    type filter hook input priority -5; policy accept;\n    udp dport {} accept\n    iifname \"{}\" accept\n  }}\n  chain forward {{\n    type filter hook forward priority -5; policy accept;\n    iifname \"{}\" accept\n    oifname \"{}\" accept\n  }}\n}}\nadd table ip nexus_wg_nat\nflush table ip nexus_wg_nat\ntable ip nexus_wg_nat {{\n  chain postrouting {{\n    type nat hook postrouting priority srcnat; policy accept;\n    ip saddr {} oifname != \"{}\" masquerade\n  }}\n}}\n",
        cfg.listen_port, cfg.interface, cfg.interface, cfg.interface, cfg.subnet_cidr, cfg.interface
    );
    let mut child = Command::new(nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes()).await;
    }
    let _ = child.wait().await;
    Ok(())
}

pub(super) async fn remove_wg_nft_tables() -> Result<(), String> {
    let Some(nft) = resolve_binary("nft") else {
        return Ok(());
    };
    let script = "add table inet nexus_wg\ndelete table inet nexus_wg\nadd table ip nexus_wg_nat\ndelete table ip nexus_wg_nat\n";
    let mut child = Command::new(nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes()).await;
    }
    let _ = child.wait().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wg_dump_and_renders_split_vs_full_client_configs() {
        let dump = "priv\tpub\t51820\toff\npeerPub1\t(none)\t1.2.3.4:55123\t10.89.0.2/32\t1700000050\t4096\t8192\t25\n";
        let stats = parse_wg_dump(dump, 1_700_000_100);
        let p = stats.get("peerPub1").unwrap();
        assert!(p.online);
        assert_eq!(p.rx_bytes, 4096);
        assert_eq!(p.tx_bytes, 8192);

        let cfg = WireGuardConfig {
            endpoint: "nexus.example.com".into(),
            server_public_key: "srvPub".into(),
            ..Default::default()
        };
        let split_cidrs = compute_split_allowed_ips(
            "10.89.0.0/24",
            &[
                "10.88.0.0/24".into(),
                "10.88.5.0/24".into(),
                "172.20.0.0/24".into(),
            ],
        );
        assert_eq!(
            split_cidrs,
            vec!["10.88.0.0/16", "10.89.0.0/24", "172.20.0.0/24"]
        );

        let split_peer = WireGuardPeer {
            id: "1".into(),
            name: "iPhone".into(),
            public_key: "peerPub1".into(),
            preshared_key: Some("psk1".into()),
            assigned_ip: "10.89.0.2".into(),
            tunnel_mode: "split".into(),
            allowed_ips: vec!["10.88.0.0/16".into(), "10.89.0.0/24".into()],
            enabled: true,
            created_at_ms: 0,
        };
        assert_eq!(
            missing_cidrs_for_peer(&split_peer, &split_cidrs),
            vec!["172.20.0.0/24"]
        );
        let rendered = render_client_config(&cfg, &split_peer, "peerPriv1", &split_cidrs);
        assert!(rendered.contains("AllowedIPs = 10.88.0.0/16, 10.89.0.0/24, 172.20.0.0/24"));
        assert!(rendered.contains("DNS = 10.88.0.1"));
        assert!(rendered.contains("PresharedKey = psk1"));
    }
}
