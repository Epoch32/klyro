//! Pure nftables compiler and applier for identity-based east-west microsegmentation.
//! Uses isolated tables (`inet klyro_microseg` + `bridge klyro_microseg_br`) so it never
//! conflicts with `klyro_fw` or `klyro_router`.

use super::types::{MicrosegConfig, MicrosegMode, MicrosegPolicyRule, WorkloadEndpoint};
use crate::system::host::resolve_binary;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Renders the `inet klyro_microseg` table (routed cross-subnet/VLAN east-west + quarantine).
pub fn render_inet_ruleset(cfg: &MicrosegConfig, endpoints: &[WorkloadEndpoint]) -> String {
    let active_enforce = cfg.mode == MicrosegMode::Enforce;
    let quarantined_ips = resolve_quarantined_ips(cfg, endpoints);
    let managed_ips: Vec<String> = endpoints
        .iter()
        .filter(|e| e.ip.parse::<Ipv4Addr>().is_ok())
        .map(|e| e.ip.clone())
        .collect();

    if !active_enforce && quarantined_ips.is_empty() {
        return "add table inet klyro_microseg\ndelete table inet klyro_microseg\n".into();
    }

    let ip_map = build_ip_map(endpoints);
    let mut out = String::new();
    out.push_str("add table inet klyro_microseg\n");
    out.push_str("flush table inet klyro_microseg\n");
    out.push_str("table inet klyro_microseg {\n");

    if !managed_ips.is_empty() {
        out.push_str("  set managed_ips {\n");
        out.push_str("    type ipv4_addr\n");
        out.push_str(&format!("    elements = {{ {} }}\n", managed_ips.join(", ")));
        out.push_str("  }\n");
    }

    out.push_str("  chain forward {\n");
    out.push_str("    type filter hook forward priority -5; policy accept;\n");
    out.push_str("    ct state established,related accept\n");

    // Quarantined workloads are dropped immediately in every direction.
    for qip in &quarantined_ips {
        out.push_str(&format!(
            "    ip saddr {qip} log prefix \"klyro-zt-quarantine: \" limit rate 5/second drop\n"
        ));
        out.push_str(&format!("    ip daddr {qip} drop\n"));
    }

    if active_enforce && !managed_ips.is_empty() {
        for rule in cfg.rules.iter().filter(|r| r.enabled) {
            for line in render_rule_lines(rule, &ip_map, false) {
                out.push_str("    ");
                out.push_str(&line);
                out.push('\n');
            }
        }
        out.push_str(
            "    ip saddr @managed_ips ip daddr @managed_ips log prefix \"klyro-zt-drop: \" limit rate 10/second drop\n",
        );
    }

    out.push_str("  }\n");
    out.push_str("}\n");
    out
}

/// Renders the `bridge klyro_microseg_br` table for same-bridge (`nxbr0`) L2 east-west
/// conntrack observation (`nf_conntrack_bridge`) and policy enforcement.
pub fn render_bridge_ruleset(cfg: &MicrosegConfig, endpoints: &[WorkloadEndpoint]) -> String {
    render_bridge_ruleset_with_ct(cfg, endpoints, true)
}

/// Renders `bridge klyro_microseg_br`, optionally emitting `ct` expressions to trigger
/// `nf_conntrack_bridge` for L2 same-bridge traffic.
pub fn render_bridge_ruleset_with_ct(
    cfg: &MicrosegConfig,
    endpoints: &[WorkloadEndpoint],
    enable_ct: bool,
) -> String {
    let active_enforce = cfg.mode == MicrosegMode::Enforce;
    let active_mode = cfg.mode != MicrosegMode::Off;
    let quarantined_ips = resolve_quarantined_ips(cfg, endpoints);
    let managed_ips: Vec<String> = endpoints
        .iter()
        .filter(|e| e.ip.parse::<Ipv4Addr>().is_ok())
        .map(|e| e.ip.clone())
        .collect();

    if !active_mode && quarantined_ips.is_empty() {
        return "add table bridge klyro_microseg_br\ndelete table bridge klyro_microseg_br\n".into();
    }
    if !active_enforce && quarantined_ips.is_empty() && !enable_ct {
        return "add table bridge klyro_microseg_br\ndelete table bridge klyro_microseg_br\n".into();
    }

    let ip_map = build_ip_map(endpoints);
    let mut out = String::new();
    out.push_str("add table bridge klyro_microseg_br\n");
    out.push_str("flush table bridge klyro_microseg_br\n");
    out.push_str("table bridge klyro_microseg_br {\n");

    if active_enforce && !managed_ips.is_empty() {
        out.push_str("  set managed_ips {\n");
        out.push_str("    type ipv4_addr\n");
        out.push_str(&format!("    elements = {{ {} }}\n", managed_ips.join(", ")));
        out.push_str("  }\n");
    }

    out.push_str("  chain forward {\n");
    out.push_str("    type filter hook forward priority 0; policy accept;\n");
    out.push_str("    ether type arp accept\n");

    for qip in &quarantined_ips {
        out.push_str(&format!("    ip saddr {qip} drop\n"));
        out.push_str(&format!("    ip daddr {qip} drop\n"));
    }

    if active_enforce {
        if enable_ct {
            // Referencing `ct` in a bridge chain activates `nf_conntrack_bridge` so allowed
            // same-bridge L2 flows also stay visible in `/proc/net/nf_conntrack`.
            out.push_str("    ct state established,related accept\n");
        }
        if !managed_ips.is_empty() {
            for rule in cfg.rules.iter().filter(|r| r.enabled) {
                for line in render_rule_lines(rule, &ip_map, true) {
                    out.push_str("    ");
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            out.push_str("    ip saddr @managed_ips ip daddr @managed_ips drop\n");
        }
    } else if enable_ct {
        // Learning/Audit mode: invoke `nf_conntrack_bridge` without blocking L2 east-west frames.
        out.push_str("    ct state new,established,related accept\n");
    }

    out.push_str("  }\n");
    out.push_str("}\n");
    out
}

/// Combined human-readable ruleset preview shown in the UI.
pub fn render_combined_preview(cfg: &MicrosegConfig, endpoints: &[WorkloadEndpoint]) -> String {
    format!(
        "# Layer-3 Routed East-West & Quarantine\n{}\n# Layer-2 Same-Bridge (nxbr0) East-West\n{}",
        render_inet_ruleset(cfg, endpoints),
        render_bridge_ruleset(cfg, endpoints)
    )
}

fn build_ip_map(endpoints: &[WorkloadEndpoint]) -> BTreeMap<&str, &str> {
    let mut map = BTreeMap::new();
    for ep in endpoints {
        if ep.ip.parse::<Ipv4Addr>().is_ok() {
            map.insert(ep.workload_id.as_str(), ep.ip.as_str());
        }
    }
    map
}

fn resolve_quarantined_ips(cfg: &MicrosegConfig, endpoints: &[WorkloadEndpoint]) -> Vec<String> {
    endpoints
        .iter()
        .filter(|ep| {
            ep.ip.parse::<Ipv4Addr>().is_ok()
                && cfg.quarantined.iter().any(|q| q == &ep.workload_id)
        })
        .map(|ep| ep.ip.clone())
        .collect()
}

fn resolve_selector(workload: &str, ip_map: &BTreeMap<&str, &str>) -> Option<String> {
    if workload == "*" {
        return Some("@managed_ips".to_string());
    }
    ip_map.get(workload).map(|ip| (*ip).to_string())
}

fn render_rule_lines(
    rule: &MicrosegPolicyRule,
    ip_map: &BTreeMap<&str, &str>,
    include_reply: bool,
) -> Vec<String> {
    let (Some(src), Some(dst)) = (
        resolve_selector(&rule.src_workload, ip_map),
        resolve_selector(&rule.dst_workload, ip_map),
    ) else {
        return Vec::new();
    };

    let protos: Vec<&str> = match rule.protocol.as_str() {
        "both" => vec!["tcp", "udp"],
        "tcp" => vec!["tcp"],
        "udp" => vec!["udp"],
        "icmp" => vec!["icmp"],
        _ => return Vec::new(),
    };

    let mut lines = Vec::new();
    for proto in protos {
        if proto == "icmp" {
            lines.push(format!("ip saddr {src} ip daddr {dst} ip protocol icmp accept"));
            if include_reply {
                lines.push(format!("ip saddr {dst} ip daddr {src} ip protocol icmp accept"));
            }
        } else if rule.dst_port > 0 {
            lines.push(format!(
                "ip saddr {src} ip daddr {dst} {proto} dport {} accept",
                rule.dst_port
            ));
            if include_reply {
                lines.push(format!(
                    "ip saddr {dst} ip daddr {src} {proto} sport {} accept",
                    rule.dst_port
                ));
            }
        } else {
            lines.push(format!("ip saddr {src} ip daddr {dst} meta l4proto {proto} accept"));
            if include_reply {
                lines.push(format!("ip saddr {dst} ip daddr {src} meta l4proto {proto} accept"));
            }
        }
    }
    lines
}

async fn run_nft(bin: &std::path::Path, script: &str) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch nft: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .await
            .map_err(|e| format!("failed to write nft script: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("failed waiting for nft: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "nftables apply failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Applies the `inet` ruleset and best-effort applies the `bridge` ruleset.
pub async fn apply_microseg_nft(
    cfg: &MicrosegConfig,
    endpoints: &[WorkloadEndpoint],
) -> Result<(), String> {
    let Some(bin) = resolve_binary("nft") else {
        // On dev hosts without nftables installed, allow state persistence cleanly when off.
        if cfg.mode == MicrosegMode::Off && cfg.quarantined.is_empty() {
            return Ok(());
        }
        return Err("nftables (`nft`) is not installed on this host".into());
    };
    let inet = render_inet_ruleset(cfg, endpoints);
    run_nft(&bin, &inet).await?;
    // Bridge table requires `nf_tables_bridge` (and `nf_conntrack_bridge` for `ct` tracking);
    // apply best-effort and fall back to stateless L2 rules when enforcing without `nf_conntrack_bridge`.
    let bridge = render_bridge_ruleset_with_ct(cfg, endpoints, true);
    if let Err(err) = run_nft(&bin, &bridge).await {
        tracing::warn!("microseg bridge nftables apply failed: {err}");
        if cfg.mode == MicrosegMode::Enforce || !cfg.quarantined.is_empty() {
            let fallback = render_bridge_ruleset_with_ct(cfg, endpoints, false);
            let _ = run_nft(&bin, &fallback).await;
        }
    }
    Ok(())
}
