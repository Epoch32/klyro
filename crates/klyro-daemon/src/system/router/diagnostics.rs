use super::validate_iface_name;
use crate::system::host::{binary_exists, resolve_binary};
use crate::system::now_unix_ms;
use serde::Serialize;
use std::fs;
use std::net::IpAddr;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct ConntrackFlow {
    pub protocol: String,
    pub state: String,
    pub ttl_secs: u64,
    pub src_ip: String,
    pub src_port: Option<u16>,
    pub dst_ip: String,
    pub dst_port: Option<u16>,
    pub reply_src: String,
    pub reply_dst: String,
    pub nat_active: bool,
    pub packets: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConntrackSnapshot {
    pub total_flows: usize,
    pub conntrack_cli_installed: bool,
    pub tcpdump_installed: bool,
    pub flows: Vec<ConntrackFlow>,
}

/// Parses a single line from `/proc/net/nf_conntrack` or `conntrack -L`.
pub fn parse_nf_conntrack_line(line: &str) -> Option<ConntrackFlow> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 6 {
        return None;
    }
    // `/proc/net/nf_conntrack` starts with `ipv4 2 tcp 6 <ttl> ...`, while `conntrack -L` starts with `tcp 6 <ttl> ...`
    let (proto_idx, ttl_idx) = if matches!(tokens[0], "ipv4" | "ipv6") {
        (2usize, 4usize)
    } else {
        (0usize, 2usize)
    };
    let protocol = tokens.get(proto_idx)?.to_ascii_lowercase();
    let ttl_secs = tokens.get(ttl_idx)?.parse::<u64>().unwrap_or(0);

    let mut state = String::new();
    let mut srcs: Vec<String> = Vec::new();
    let mut dsts: Vec<String> = Vec::new();
    let mut sports: Vec<u16> = Vec::new();
    let mut dports: Vec<u16> = Vec::new();
    let mut packets = 0u64;
    let mut bytes = 0u64;

    for tok in &tokens[(ttl_idx + 1)..] {
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "src" => srcs.push(v.to_string()),
                "dst" => dsts.push(v.to_string()),
                "sport" => {
                    if let Ok(p) = v.parse::<u16>() {
                        sports.push(p);
                    }
                }
                "dport" => {
                    if let Ok(p) = v.parse::<u16>() {
                        dports.push(p);
                    }
                }
                "packets" => packets += v.parse::<u64>().unwrap_or(0),
                "bytes" => bytes += v.parse::<u64>().unwrap_or(0),
                _ => {}
            }
        } else if state.is_empty()
            && !tok.starts_with('[')
            && tok.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        {
            state = tok.to_string();
        }
    }

    let src_ip = srcs.first()?.clone();
    let dst_ip = dsts.first()?.clone();
    let reply_src = srcs.get(1).cloned().unwrap_or_default();
    let reply_dst = dsts.get(1).cloned().unwrap_or_default();
    let nat_active = !reply_src.is_empty()
        && !reply_dst.is_empty()
        && (reply_src != dst_ip || reply_dst != src_ip);

    Some(ConntrackFlow {
        protocol,
        state: if state.is_empty() {
            "ACTIVE".into()
        } else {
            state
        },
        ttl_secs,
        src_ip,
        src_port: sports.first().copied(),
        dst_ip,
        dst_port: dports.first().copied(),
        reply_src,
        reply_dst,
        nat_active,
        packets,
        bytes,
    })
}

async fn read_raw_conntrack() -> String {
    if let Ok(text) = fs::read_to_string("/proc/net/nf_conntrack") {
        text
    } else if let Some(bin) = resolve_binary("conntrack") {
        Command::new(bin)
            .args(["-L", "-o", "extended"])
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    }
}

/// Reads and parses all active kernel conntrack flows from `/proc/net/nf_conntrack`
/// (falling back to `conntrack -L`).
pub async fn read_all_conntrack_flows() -> Vec<ConntrackFlow> {
    let raw = read_raw_conntrack().await;
    raw.lines().filter_map(parse_nf_conntrack_line).collect()
}

/// Lists active kernel conntrack flows from `/proc/net/nf_conntrack` (falling back to `conntrack -L`).
pub async fn list_conntrack_flows(filter: &str, limit: usize) -> ConntrackSnapshot {
    let conntrack_cli_installed = binary_exists("conntrack");
    let tcpdump_installed = binary_exists("tcpdump");
    let needle = filter.trim().to_ascii_lowercase();
    let max_rows = limit.clamp(1, 500);

    let mut all = read_all_conntrack_flows().await;
    let total_flows = all.len();
    if !needle.is_empty() {
        all.retain(|f| {
            f.src_ip.to_ascii_lowercase().contains(&needle)
                || f.dst_ip.to_ascii_lowercase().contains(&needle)
                || f.reply_src.to_ascii_lowercase().contains(&needle)
                || f.reply_dst.to_ascii_lowercase().contains(&needle)
                || f.protocol.contains(&needle)
                || f.state.to_ascii_lowercase().contains(&needle)
                || f.src_port.is_some_and(|p| p.to_string().contains(&needle))
                || f.dst_port.is_some_and(|p| p.to_string().contains(&needle))
        });
    }
    all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| b.ttl_secs.cmp(&a.ttl_secs)));
    all.truncate(max_rows);

    ConntrackSnapshot {
        total_flows,
        conntrack_cli_installed,
        tcpdump_installed,
        flows: all,
    }
}

/// Drops a specific tracked flow using `conntrack -D`.
pub async fn drop_conntrack_flow(
    protocol: &str,
    src_ip: &str,
    dst_ip: &str,
    src_port: Option<u16>,
    dst_port: Option<u16>,
) -> Result<(), String> {
    let proto = protocol.trim().to_ascii_lowercase();
    if !matches!(proto.as_str(), "tcp" | "udp" | "icmp") {
        return Err(format!("unsupported protocol '{proto}'"));
    }
    let src: IpAddr = src_ip
        .trim()
        .parse()
        .map_err(|_| format!("invalid source IP '{src_ip}'"))?;
    let dst: IpAddr = dst_ip
        .trim()
        .parse()
        .map_err(|_| format!("invalid destination IP '{dst_ip}'"))?;
    let bin = resolve_binary("conntrack")
        .ok_or_else(|| "conntrack CLI not installed — run `apt install conntrack`".to_string())?;

    let mut args = vec![
        "-D".to_string(),
        "-p".into(),
        proto,
        "-s".into(),
        src.to_string(),
        "-d".into(),
        dst.to_string(),
    ];
    if let Some(sp) = src_port {
        args.push("--sport".into());
        args.push(sp.to_string());
    }
    if let Some(dp) = dst_port {
        args.push("--dport".into());
        args.push(dp.to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = Command::new(bin)
        .args(&arg_refs)
        .output()
        .await
        .map_err(|e| format!("failed to run conntrack: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "flow no longer active or conntrack delete failed".into()
        } else {
            err
        });
    }
    Ok(())
}

/// Validates a BPF filter string passed directly as argv to `tcpdump` (never via shell).
pub fn validate_bpf_filter(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() > 160 {
        return Err("BPF filter exceeds 160 characters".into());
    }
    if !trimmed.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b' ' | b'.' | b':' | b'/' | b'-' | b'_' | b'(' | b')' | b'!' | b'=' | b'<' | b'>'
            )
    }) {
        return Err("BPF filter contains unsupported characters".into());
    }
    Ok(trimmed.to_string())
}

/// Captures live packets on an interface into a Wireshark-ready `.pcap` byte buffer.
pub async fn capture_pcap(
    raw_iface: &str,
    raw_filter: &str,
    duration_secs: u64,
    max_packets: u32,
) -> Result<Vec<u8>, String> {
    let iface = if raw_iface.trim() == "any" {
        "any".to_string()
    } else {
        validate_iface_name(raw_iface)?
    };
    let filter = validate_bpf_filter(raw_filter)?;
    let secs = duration_secs.clamp(1, 30);
    let pkts = max_packets.clamp(1, 5000);
    let tcpdump = resolve_binary("tcpdump")
        .ok_or_else(|| "tcpdump not installed — install tcpdump to capture .pcap files".to_string())?;

    let tmp_path = std::env::temp_dir().join(format!("klyro-cap-{}.pcap", now_unix_ms()));
    let tmp_str = tmp_path.to_string_lossy().to_string();
    let pkt_str = pkts.to_string();

    let mut args = vec![
        "-i".to_string(),
        iface,
        "-s".into(),
        "0".into(),
        "-n".into(),
        "-U".into(),
        "-c".into(),
        pkt_str,
        "-w".into(),
        tmp_str,
    ];
    if !filter.is_empty() {
        args.push(filter);
    }

    let mut child = Command::new(tcpdump)
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch tcpdump: {e}"))?;

    let pid = child.id();
    let timed = tokio::time::timeout(Duration::from_secs(secs), child.wait()).await;
    if timed.is_err() {
        // Send SIGINT so tcpdump cleanly flushes the .pcap file header and buffered packets.
        if let Some(p) = pid
            && let Some(kill_bin) = resolve_binary("kill")
        {
            let _ = Command::new(kill_bin)
                .args(["-INT", &p.to_string()])
                .output()
                .await;
        }
        if tokio::time::timeout(Duration::from_secs(2), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    let bytes = fs::read(&tmp_path).map_err(|e| format!("capture produced no pcap data: {e}"))?;
    let _ = fs::remove_file(&tmp_path);
    if bytes.len() < 24 {
        return Err("capture finished with empty pcap (check permissions or interface name)".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_nf_conntrack_tcp_nat_and_udp_lines() {
        let tcp_line = "ipv4     2 tcp      6 431990 ESTABLISHED src=10.42.20.15 dst=1.1.1.1 sport=51234 dport=443 packets=18 bytes=2400 src=1.1.1.1 dst=203.0.113.5 sport=443 dport=51234 packets=22 bytes=15200 [ASSURED] mark=0 use=2";
        let f = parse_nf_conntrack_line(tcp_line).expect("parse tcp");
        assert_eq!(f.protocol, "tcp");
        assert_eq!(f.state, "ESTABLISHED");
        assert_eq!(f.src_ip, "10.42.20.15");
        assert_eq!(f.dst_port, Some(443));
        assert!(f.nat_active);
        assert_eq!(f.reply_dst, "203.0.113.5");
        assert_eq!(f.bytes, 17600);
        assert_eq!(f.packets, 40);

        let udp_line = "udp      17 29 src=10.88.0.5 dst=10.88.0.1 sport=44112 dport=53 src=10.88.0.1 dst=10.88.0.5 sport=53 dport=44112 [ASSURED]";
        let u = parse_nf_conntrack_line(udp_line).expect("parse udp");
        assert_eq!(u.protocol, "udp");
        assert!(!u.nat_active);
        assert_eq!(u.dst_port, Some(53));

        let icmp_line = "ipv4     2 icmp     1 29 src=10.88.0.3 dst=10.88.0.4 type=8 code=0 id=575 src=10.88.0.4 dst=10.88.0.3 type=0 code=0 id=575 mark=0 zone=0 use=2";
        let ic = parse_nf_conntrack_line(icmp_line).expect("parse icmp");
        assert_eq!(ic.protocol, "icmp");
        assert_eq!(ic.src_ip, "10.88.0.3");
        assert_eq!(ic.dst_ip, "10.88.0.4");
        assert_eq!(ic.src_port, None);
        assert_eq!(ic.dst_port, None);
        assert!(!ic.nat_active);
    }

    #[test]
    fn validates_bpf_filters_safely() {
        assert!(validate_bpf_filter("host 10.42.20.5 and (port 443 or port 53)").is_ok());
        assert!(validate_bpf_filter("udp port 51820").is_ok());
        assert!(validate_bpf_filter("port 80; rm -rf /").is_err());
        assert!(validate_bpf_filter("$(whoami)").is_err());
    }
}
