use super::{QosRule, QosRuleView, RouterConfig};
use crate::system::host::resolve_binary;
use std::collections::HashMap;
use tokio::process::Command;

/// Builds deterministic `tc qdisc replace ... cake` arguments for a QoS shaping rule.
pub fn build_cake_args(rule: &QosRule) -> Vec<String> {
    let mut args = vec![
        "qdisc".into(),
        "replace".into(),
        "dev".into(),
        rule.interface.clone(),
        "root".into(),
        "cake".into(),
        "bandwidth".into(),
        format!("{}mbit", rule.bandwidth_mbps),
    ];
    let diffserv = match rule.diffserv.as_str() {
        "besteffort" => "besteffort",
        "diffserv3" => "diffserv3",
        "diffserv8" => "diffserv8",
        _ => "diffserv4",
    };
    args.push(diffserv.into());
    if rule.nat_aware {
        args.push("nat".into());
    }
    if rule.wash {
        args.push("wash".into());
    }
    if rule.ack_filter {
        args.push("ack-filter".into());
    }
    args
}

/// Applies all configured CAKE QoS shapers via `tc qdisc`.
pub async fn reconcile_qos(cfg: &RouterConfig) -> Result<(), String> {
    if cfg.qos_rules.is_empty() {
        return Ok(());
    }
    let tc_bin = resolve_binary("tc")
        .ok_or_else(|| "tc binary not found — install iproute2 for CAKE QoS".to_string())?;

    for rule in &cfg.qos_rules {
        if !rule.enabled {
            let _ = Command::new(&tc_bin)
                .args(["qdisc", "del", "dev", &rule.interface, "root"])
                .output()
                .await;
            continue;
        }
        let args = build_cake_args(rule);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = Command::new(&tc_bin)
            .args(&arg_refs)
            .output()
            .await
            .map_err(|e| format!("failed to spawn tc: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!(
                "tc cake on {} failed: {err}",
                rule.interface
            ));
        }
    }
    Ok(())
}

/// Restores default kernel qdisc on an interface when a QoS rule is deleted.
pub async fn teardown_qos_iface(iface: &str) {
    let Some(tc_bin) = resolve_binary("tc") else {
        return;
    };
    let _ = Command::new(tc_bin)
        .args(["qdisc", "del", "dev", iface, "root"])
        .output()
        .await;
}

/// Probes live `tc -s qdisc show` counters across all interfaces in one invocation.
pub async fn probe_qos_stats(rules: &[QosRule]) -> Vec<QosRuleView> {
    let mut by_iface = HashMap::new();
    if !rules.is_empty()
        && let Some(bin) = resolve_binary("tc")
        && let Ok(out) = Command::new(bin).args(["-s", "qdisc", "show"]).output().await
        && out.status.success()
    {
        by_iface = parse_tc_cake_all(&String::from_utf8_lossy(&out.stdout));
    }

    rules
        .iter()
        .map(|r| {
            let stats = by_iface.get(r.interface.as_str()).copied();
            let (active, (sent_bytes, sent_packets, dropped, ecn_marked)) = match stats {
                Some(s) => (true, s),
                None => (false, (0, 0, 0, 0)),
            };
            QosRuleView {
                id: r.id.clone(),
                interface: r.interface.clone(),
                bandwidth_mbps: r.bandwidth_mbps,
                diffserv: r.diffserv.clone(),
                nat_aware: r.nat_aware,
                wash: r.wash,
                ack_filter: r.ack_filter,
                comment: r.comment.clone(),
                enabled: r.enabled,
                active,
                sent_bytes,
                sent_packets,
                dropped,
                ecn_marked,
            }
        })
        .collect()
}

fn parse_tc_cake_all(text: &str) -> HashMap<String, (u64, u64, u64, u64)> {
    let mut map = HashMap::new();
    let mut cur_iface: Option<String> = None;
    let mut sb = 0u64;
    let mut sp = 0u64;
    let mut dr = 0u64;
    let mut ecn = 0u64;

    let flush = |iface: Option<String>,
                 sb: u64,
                 sp: u64,
                 dr: u64,
                 ecn: u64,
                 map: &mut HashMap<String, (u64, u64, u64, u64)>| {
        if let Some(dev) = iface {
            map.insert(dev, (sb, sp, dr, ecn));
        }
    };

    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
            flush(cur_iface.take(), sb, sp, dr, ecn, &mut map);
            sb = 0;
            sp = 0;
            dr = 0;
            ecn = 0;
            let mut cols = line.split_whitespace();
            if cols.next() == Some("qdisc") && cols.next() == Some("cake") {
                while let Some(tok) = cols.next() {
                    if tok == "dev" {
                        cur_iface = cols.next().map(ToString::to_string);
                        break;
                    }
                }
            }
        } else if cur_iface.is_some() {
            parse_tc_cake_line(line.trim(), &mut sb, &mut sp, &mut dr, &mut ecn);
        }
    }
    flush(cur_iface, sb, sp, dr, ecn, &mut map);
    map
}

#[cfg_attr(not(test), allow(dead_code))]
fn parse_tc_cake_counters(
    text: &str,
    sent_bytes: &mut u64,
    sent_packets: &mut u64,
    dropped: &mut u64,
    ecn_marked: &mut u64,
) {
    for line in text.lines() {
        parse_tc_cake_line(line.trim(), sent_bytes, sent_packets, dropped, ecn_marked);
    }
}

fn parse_tc_cake_line(
    trimmed: &str,
    sent_bytes: &mut u64,
    sent_packets: &mut u64,
    dropped: &mut u64,
    ecn_marked: &mut u64,
) {
    if let Some(rest) = trimmed.strip_prefix("Sent ") {
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 3 {
            *sent_bytes = cols[0].parse().unwrap_or(0);
            *sent_packets = cols[2].parse().unwrap_or(0);
        }
        if let Some(idx) = rest.find("dropped ")
            && let Some(num) = rest[idx + 8..].split(|c: char| !c.is_ascii_digit()).next()
        {
            *dropped = num.parse().unwrap_or(0);
        }
    } else if trimmed.starts_with("pk_delay") || trimmed.contains("marked") {
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.first().copied() == Some("marked") {
            *ecn_marked = cols.iter().skip(1).filter_map(|c| c.parse::<u64>().ok()).sum();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cake_diffserv_args_and_parses_tc_stats() {
        let rule = QosRule {
            id: "qos-1".into(),
            interface: "enp3s0".into(),
            bandwidth_mbps: 250,
            diffserv: "diffserv4".into(),
            nat_aware: true,
            wash: false,
            ack_filter: true,
            comment: "WAN uplink".into(),
            enabled: true,
        };
        let args = build_cake_args(&rule);
        assert_eq!(
            args,
            vec![
                "qdisc",
                "replace",
                "dev",
                "enp3s0",
                "root",
                "cake",
                "bandwidth",
                "250mbit",
                "diffserv4",
                "nat",
                "ack-filter"
            ]
        );

        let sample = "qdisc cake 8001: root refcnt 2 bandwidth 250Mbit diffserv4 triple-isolate nat ack-filter\n Sent 1234567 bytes 9876 pkt (dropped 12, overlimits 45 requeues 0)\n marked 0 3 1 0\n";
        let (mut sb, mut sp, mut dr, mut ecn) = (0, 0, 0, 0);
        parse_tc_cake_counters(sample, &mut sb, &mut sp, &mut dr, &mut ecn);
        assert_eq!(sb, 1_234_567);
        assert_eq!(sp, 9876);
        assert_eq!(dr, 12);
        assert_eq!(ecn, 4);

        let multi = "qdisc noqueue 0: dev lo root refcnt 2\n Sent 0 bytes 0 pkt (dropped 0, overlimits 0 requeues 0)\nqdisc cake 8001: dev enp3s0 root refcnt 2 bandwidth 250Mbit\n Sent 42000 bytes 300 pkt (dropped 3, overlimits 0 requeues 0)\n marked 1 2 0 0\n";
        let map = parse_tc_cake_all(multi);
        assert_eq!(map.get("enp3s0"), Some(&(42000, 300, 3, 3)));
        assert!(!map.contains_key("lo"));
    }
}
