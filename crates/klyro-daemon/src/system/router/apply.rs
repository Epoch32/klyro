use super::nft::{render_router_nft, render_wg_exit_conf};
use super::{RouterConfig, VlanBridgeConfig, VpnExitGateway, VpnGatewayView};
use crate::system::host::{binary_exists, resolve_binary};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const WG_DIR: &str = "/etc/wireguard";
const KLYRO_ROUTE_PROTO: &str = "42";
const KLYRO_LOCAL_PREF: &str = "500";

/// Cleanly removes a deleted VLAN bridge and its optional 802.1Q VLAN subinterface from Linux.
pub async fn teardown_vlan_bridge(v: &VlanBridgeConfig) {
    let Some(ip_bin) = resolve_binary("ip") else {
        return;
    };
    if !v.parent_iface.trim().is_empty()
        && let Some(vid) = v.vlan_id
    {
        let subif = vlan_subif_name(v.parent_iface.trim(), vid);
        let _ = Command::new(&ip_bin)
            .args(["link", "del", "dev", &subif])
            .output()
            .await;
    }
    let _ = Command::new(&ip_bin)
        .args(["link", "del", "dev", &v.bridge_name])
        .output()
        .await;
}

fn vlan_subif_name(parent: &str, vlan_id: u16) -> String {
    let candidate = format!("{parent}.{vlan_id}");
    if candidate.len() <= 15 {
        candidate
    } else {
        format!("vlan{vlan_id}")
    }
}

/// Applies VLAN bridges, WireGuard exit gateways, static routes (`proto 42`), PBR `ip rule`s,
/// and `nftables` zone matrix + NAT tables to the Linux kernel.
pub async fn reconcile_router(cfg: &RouterConfig) -> Result<(), String> {
    let needs_forwarding = cfg.vlans.iter().any(|v| v.enabled)
        || cfg.static_routes.iter().any(|r| r.enabled)
        || cfg.vpn_gateways.iter().any(|g| g.enabled)
        || cfg.policy_routes.iter().any(|r| r.enabled);
    if needs_forwarding {
        let _ = fs::write("/proc/sys/net/ipv4/ip_forward", "1\n");
    }

    reconcile_vlans(cfg).await?;
    reconcile_vpn_gateways(cfg).await?;
    reconcile_static_routes(cfg).await?;
    reconcile_policy_routes(cfg).await?;
    super::qos::reconcile_qos(cfg).await?;

    let nft_script = render_router_nft(cfg);
    let has_nft_rules =
        nft_script.contains("chain forward") || nft_script.contains("chain postrouting");
    if binary_exists("nft") {
        apply_nft_script(&nft_script).await?;
    } else if has_nft_rules {
        return Err("nft binary not found — install nftables to apply zone firewall / NAT".into());
    }
    Ok(())
}

async fn reconcile_vlans(cfg: &RouterConfig) -> Result<(), String> {
    if cfg.vlans.is_empty() {
        return Ok(());
    }
    let ip_bin = resolve_binary("ip").ok_or_else(|| "iproute2 'ip' binary not found".to_string())?;
    for v in &cfg.vlans {
        if !v.enabled {
            let _ = Command::new(&ip_bin)
                .args(["link", "set", "dev", &v.bridge_name, "down"])
                .output()
                .await;
            continue;
        }
        let exists = Command::new(&ip_bin)
            .args(["link", "show", "dev", &v.bridge_name])
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !exists {
            run_cmd(&ip_bin, &["link", "add", "name", &v.bridge_name, "type", "bridge"]).await?;
        }
        run_cmd(&ip_bin, &["link", "set", "dev", &v.bridge_name, "up"]).await?;
        run_cmd(&ip_bin, &["-4", "addr", "replace", &v.cidr, "dev", &v.bridge_name]).await?;

        if !v.parent_iface.trim().is_empty()
            && let Some(vid) = v.vlan_id
        {
            let subif = vlan_subif_name(v.parent_iface.trim(), vid);
            let sub_exists = Command::new(&ip_bin)
                .args(["link", "show", "dev", &subif])
                .output()
                .await
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !sub_exists {
                let vid_str = vid.to_string();
                run_cmd(
                    &ip_bin,
                    &[
                        "link",
                        "add",
                        "link",
                        v.parent_iface.trim(),
                        "name",
                        &subif,
                        "type",
                        "vlan",
                        "id",
                        &vid_str,
                    ],
                )
                .await?;
            }
            run_cmd(&ip_bin, &["link", "set", "dev", &subif, "master", &v.bridge_name]).await?;
            run_cmd(&ip_bin, &["link", "set", "dev", &subif, "up"]).await?;
        }
    }
    Ok(())
}

async fn reconcile_vpn_gateways(cfg: &RouterConfig) -> Result<(), String> {
    let wg_quick = resolve_binary("wg-quick");
    let active_names: BTreeSet<&str> = cfg.vpn_gateways.iter().map(|g| g.interface.as_str()).collect();

    if let Ok(entries) = fs::read_dir(WG_DIR) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if let Some(stem) = fname.strip_suffix(".conf")
                && stem.starts_with("wg-exit-")
                && !active_names.contains(stem)
            {
                if let Some(ref bin) = wg_quick {
                    let _ = Command::new(bin).args(["down", stem]).output().await;
                }
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    if cfg.vpn_gateways.is_empty() {
        return Ok(());
    }
    let Some(wg_quick) = wg_quick else {
        return Err("wg-quick not installed — install wireguard-tools for VPN exit gateways".into());
    };
    fs::create_dir_all(WG_DIR).map_err(|e| format!("create {WG_DIR}: {e}"))?;

    for gw in &cfg.vpn_gateways {
        let conf_path = Path::new(WG_DIR).join(format!("{}.conf", gw.interface));
        let content = render_wg_exit_conf(gw);
        fs::write(&conf_path, content).map_err(|e| format!("write {}: {e}", conf_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&conf_path, fs::Permissions::from_mode(0o600));
        }

        let _ = Command::new(&wg_quick).args(["down", &gw.interface]).output().await;
        if gw.enabled {
            run_cmd(&wg_quick, &["up", &gw.interface]).await?;
        }
    }
    Ok(())
}

async fn reconcile_static_routes(cfg: &RouterConfig) -> Result<(), String> {
    let Some(ip_bin) = resolve_binary("ip") else {
        if cfg.static_routes.iter().any(|r| r.enabled) {
            return Err("iproute2 'ip' binary not found".into());
        }
        return Ok(());
    };
    let _ = Command::new(&ip_bin)
        .args(["-4", "route", "flush", "proto", KLYRO_ROUTE_PROTO])
        .output()
        .await;

    for r in cfg.static_routes.iter().filter(|r| r.enabled) {
        let mut args: Vec<String> = vec![
            "-4".into(),
            "route".into(),
            "replace".into(),
            r.destination.clone(),
            "via".into(),
            r.gateway.clone(),
        ];
        if !r.interface.trim().is_empty() {
            args.push("dev".into());
            args.push(r.interface.trim().to_string());
        }
        if let Some(m) = r.metric {
            args.push("metric".into());
            args.push(m.to_string());
        }
        args.push("proto".into());
        args.push(KLYRO_ROUTE_PROTO.into());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_cmd(&ip_bin, &arg_refs).await?;
    }
    Ok(())
}

async fn reconcile_policy_routes(cfg: &RouterConfig) -> Result<(), String> {
    let Some(ip_bin) = resolve_binary("ip") else {
        if cfg.policy_routes.iter().any(|r| r.enabled) {
            return Err("iproute2 'ip' binary not found".into());
        }
        return Ok(());
    };

    // Remove previous local-bypass rule (pref 500) and PBR rules targeting Klyro tables 100..=249.
    let _ = Command::new(&ip_bin)
        .args(["-4", "rule", "del", "pref", KLYRO_LOCAL_PREF])
        .output()
        .await;
    if let Ok(out) = Command::new(&ip_bin).args(["-4", "rule", "show"]).output().await {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let Some(pref) = cols.first().and_then(|c| c.strip_suffix(':')) else {
                continue;
            };
            let table_num = cols
                .windows(2)
                .find(|w| w[0] == "lookup")
                .and_then(|w| w[1].parse::<u32>().ok());
            if let Some(tbl) = table_num
                && (100..=249).contains(&tbl)
            {
                let _ = Command::new(&ip_bin)
                    .args(["-4", "rule", "del", "pref", pref])
                    .output()
                    .await;
            }
        }
    }

    let active_pbr: Vec<(&super::PolicyRouteRule, u32)> = cfg
        .policy_routes
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|pr| {
            let gw = cfg.vpn_gateways.iter().find(|g| g.id == pr.gateway_id && g.enabled)?;
            Some((pr, gw.table_id))
        })
        .collect();

    if active_pbr.is_empty() {
        return Ok(());
    }

    // Preserve local LAN / VLAN / SDN / static routes (anything more specific than 0.0.0.0/0)
    // before steering internet-bound default traffic into VPN exit tables 100..=249.
    run_cmd(
        &ip_bin,
        &[
            "-4",
            "rule",
            "add",
            "lookup",
            "main",
            "suppress_prefixlength",
            "0",
            "pref",
            KLYRO_LOCAL_PREF,
        ],
    )
    .await?;

    for (pr, table_id) in active_pbr {
        let tbl = table_id.to_string();
        let prio = pr.priority.to_string();
        run_cmd(
            &ip_bin,
            &[
                "-4",
                "rule",
                "add",
                "from",
                &pr.source_cidr,
                "lookup",
                &tbl,
                "pref",
                &prio,
            ],
        )
        .await?;
    }
    Ok(())
}

async fn apply_nft_script(script: &str) -> Result<(), String> {
    let nft_bin = resolve_binary("nft").ok_or_else(|| "nft binary not found".to_string())?;
    let mut child = Command::new(nft_bin)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn nft: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .await
            .map_err(|e| format!("failed writing router nft ruleset: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("nft wait failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "nft exited with non-zero status".into()
        } else {
            format!("nft apply failed: {err}")
        });
    }
    Ok(())
}

async fn run_cmd(bin: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .await
        .map_err(|e| format!("spawn {} failed: {e}", bin.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("{} {} failed: {err}", bin.display(), args.join(" ")));
    }
    Ok(())
}

/// Probes live WireGuard interface telemetry (`wg show all dump`) in a single invocation.
pub async fn probe_vpn_gateways(gws: &[VpnExitGateway]) -> Vec<VpnGatewayView> {
    let mut by_iface = HashMap::new();
    if !gws.is_empty()
        && let Some(bin) = resolve_binary("wg")
        && let Ok(out) = Command::new(bin).args(["show", "all", "dump"]).output().await
        && out.status.success()
    {
        by_iface = parse_wg_all_dump(&String::from_utf8_lossy(&out.stdout));
    }

    gws.iter()
        .map(|gw| {
            let stats = by_iface.get(gw.interface.as_str()).copied();
            let (active, (latest_handshake_epoch, rx_bytes, tx_bytes)) = match stats {
                Some(s) => (true, s),
                None => (false, (0, 0, 0)),
            };
            VpnGatewayView {
                id: gw.id.clone(),
                name: gw.name.clone(),
                interface: gw.interface.clone(),
                table_id: gw.table_id,
                address: gw.address.clone(),
                peer_public_key: gw.peer_public_key.clone(),
                endpoint: gw.endpoint.clone(),
                dns: gw.dns.clone(),
                mtu: gw.mtu,
                enabled: gw.enabled,
                active,
                rx_bytes,
                tx_bytes,
                latest_handshake_epoch,
            }
        })
        .collect()
}

fn parse_wg_all_dump(text: &str) -> HashMap<String, (u64, u64, u64)> {
    let mut map: HashMap<String, (u64, u64, u64)> = HashMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 2 && !cols[0].is_empty() {
            let entry = map.entry(cols[0].to_string()).or_insert((0, 0, 0));
            if cols.len() >= 8 {
                let hs = cols[5].parse().unwrap_or(0);
                let rx = cols[6].parse().unwrap_or(0);
                let tx = cols[7].parse().unwrap_or(0);
                entry.0 = entry.0.max(hs);
                entry.1 += rx;
                entry.2 += tx;
            }
        }
    }
    map
}

/// Returns the live IPv4 main routing table from `ip -4 route show`.
pub async fn probe_kernel_routes() -> Vec<String> {
    let Some(ip_bin) = resolve_binary("ip") else {
        return Vec::new();
    };
    let Ok(out) = Command::new(ip_bin).args(["-4", "route", "show"]).output().await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(100)
        .map(ToString::to_string)
        .collect()
}

/// Returns the live IPv4 policy routing rules from `ip -4 rule show`.
pub async fn probe_kernel_rules() -> Vec<String> {
    let Some(ip_bin) = resolve_binary("ip") else {
        return Vec::new();
    };
    let Ok(out) = Command::new(ip_bin).args(["-4", "rule", "show"]).output().await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(64)
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wg_show_all_dump_counters() {
        let raw = "wg-exit-0\tpriv\tpub\t0\toff\nwg-exit-0\tpeer\t(none)\t1.2.3.4:51820\t0.0.0.0/0\t1700000000\t1024\t2048\t25\n";
        let m = parse_wg_all_dump(raw);
        assert_eq!(m.get("wg-exit-0"), Some(&(1700000000, 1024, 2048)));
    }
}
