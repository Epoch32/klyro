use super::host::{binary_exists, resolve_binary};
use super::{TaskHub, now_unix_ms};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirewallRule {
    pub id: String,
    pub direction: String, // "input" | "forward"
    pub action: String,    // "accept" | "drop" | "reject"
    pub protocol: String,  // "tcp" | "udp" | "both" | "icmp"
    pub port: String,      // "" | "443" | "60000-60100"
    pub source_cidr: String,
    pub comment: String,
    pub enabled: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortForwardRule {
    pub id: String,
    pub protocol: String, // "tcp" | "udp" | "both"
    pub external_port: u16,
    pub target_ip: String,
    pub target_port: u16,
    pub workload_id: Option<String>,
    pub comment: String,
    pub enabled: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirewallConfig {
    pub enabled: bool,
    pub default_input_policy: String, // "accept" | "drop"
    pub rules: Vec<FirewallRule>,
    pub port_forwards: Vec<PortForwardRule>,
}

impl Default for FirewallConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_input_policy: "accept".into(),
            rules: Vec::new(),
            port_forwards: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FirewallStatus {
    pub nft_installed: bool,
    pub ufw_active: bool,
    pub applied: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirewallSnapshot {
    pub config: FirewallConfig,
    pub status: FirewallStatus,
}

#[derive(Clone)]
pub struct FirewallManager {
    file_path: PathBuf,
    config: Arc<RwLock<FirewallConfig>>,
    last_error: Arc<RwLock<Option<String>>>,
}

impl FirewallManager {
    pub fn new(data_dir: &Path) -> Self {
        let file_path = data_dir.join("firewall.json");
        let loaded = fs::read_to_string(&file_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<FirewallConfig>(&raw).ok())
            .unwrap_or_default();
        Self {
            file_path,
            config: Arc::new(RwLock::new(loaded)),
            last_error: Arc::new(RwLock::new(None)),
        }
    }

    pub fn snapshot(&self) -> FirewallSnapshot {
        let config = self.config.read().expect("fw read").clone();
        let last_error = self.last_error.read().expect("fw err read").clone();
        let nft_installed = binary_exists("nft");
        let ufw_active = is_ufw_active();
        let applied = nft_installed && (config.enabled || config.port_forwards.iter().any(|p| p.enabled)) && last_error.is_none();
        FirewallSnapshot {
            config,
            status: FirewallStatus {
                nft_installed,
                ufw_active,
                applied,
                last_error,
            },
        }
    }

    pub async fn update_settings(
        &self,
        tasks: &TaskHub,
        enabled: bool,
        default_input_policy: &str,
    ) -> Result<FirewallSnapshot, String> {
        let policy = match default_input_policy.trim().to_ascii_lowercase().as_str() {
            "accept" => "accept",
            "drop" => "drop",
            other => return Err(format!("invalid default policy '{other}' (expected accept or drop)")),
        };
        let prev = self.config.read().expect("fw read").clone();
        {
            let mut g = self.config.write().expect("fw write");
            g.enabled = enabled;
            g.default_input_policy = policy.into();
        }
        if let Err(e) = self.persist_and_apply().await {
            *self.config.write().expect("fw rollback") = prev;
            return Err(e);
        }
        tasks.record_instant(
            "firewall.config",
            format!("Firewall {} (default {})", if enabled { "enabled" } else { "disabled" }, policy),
            "nftables",
            true,
            format!("Applied nftables firewall settings (enabled={enabled}, input={policy})"),
        );
        tasks.notify_state_changed("networking");
        Ok(self.snapshot())
    }

    pub async fn add_rule(&self, tasks: &TaskHub, mut rule: FirewallRule) -> Result<FirewallSnapshot, String> {
        validate_firewall_rule(&mut rule)?;
        if rule.id.is_empty() {
            rule.id = format!("fw-{}", now_unix_ms());
        }
        rule.created_at_ms = now_unix_ms();

        let prev = self.config.read().expect("fw read").clone();
        {
            let mut g = self.config.write().expect("fw write");
            g.rules.push(rule.clone());
        }
        if let Err(e) = self.persist_and_apply().await {
            *self.config.write().expect("fw rollback") = prev;
            return Err(e);
        }
        tasks.record_instant(
            "firewall.rule",
            format!("Added firewall rule {} {}", rule.action, rule.protocol),
            &rule.id,
            true,
            format!("{} {} port {} on {}", rule.action, rule.protocol, rule.port, rule.direction),
        );
        tasks.notify_state_changed("networking");
        Ok(self.snapshot())
    }

    pub async fn delete_rule(&self, tasks: &TaskHub, id: &str) -> Result<FirewallSnapshot, String> {
        let prev = self.config.read().expect("fw read").clone();
        let removed = {
            let mut g = self.config.write().expect("fw write");
            let before = g.rules.len();
            g.rules.retain(|r| r.id != id);
            g.rules.len() != before
        };
        if !removed {
            return Err(format!("firewall rule '{id}' not found"));
        }
        if let Err(e) = self.persist_and_apply().await {
            *self.config.write().expect("fw rollback") = prev;
            return Err(e);
        }
        tasks.record_instant("firewall.rule", format!("Deleted firewall rule {id}"), id, true, "Rule removed");
        tasks.notify_state_changed("networking");
        Ok(self.snapshot())
    }

    pub async fn add_port_forward(
        &self,
        tasks: &TaskHub,
        mut pf: PortForwardRule,
    ) -> Result<FirewallSnapshot, String> {
        validate_port_forward(&mut pf)?;
        if pf.id.is_empty() {
            pf.id = format!("pf-{}", now_unix_ms());
        }
        pf.created_at_ms = now_unix_ms();

        let prev = self.config.read().expect("fw read").clone();
        {
            let mut g = self.config.write().expect("fw write");
            if g.port_forwards
                .iter()
                .any(|existing| existing.external_port == pf.external_port && protocols_overlap(&existing.protocol, &pf.protocol))
            {
                return Err(format!(
                    "external port {} ({}) is already forwarded",
                    pf.external_port, pf.protocol
                ));
            }
            g.port_forwards.push(pf.clone());
        }
        if let Err(e) = self.persist_and_apply().await {
            *self.config.write().expect("fw rollback") = prev;
            return Err(e);
        }
        tasks.record_instant(
            "firewall.forward",
            format!("Forward :{} -> {}:{}", pf.external_port, pf.target_ip, pf.target_port),
            &pf.id,
            true,
            format!("Forwarded {} :{} to {}:{}", pf.protocol, pf.external_port, pf.target_ip, pf.target_port),
        );
        tasks.notify_state_changed("networking");
        Ok(self.snapshot())
    }

    pub async fn delete_port_forward(&self, tasks: &TaskHub, id: &str) -> Result<FirewallSnapshot, String> {
        let prev = self.config.read().expect("fw read").clone();
        let removed = {
            let mut g = self.config.write().expect("fw write");
            let before = g.port_forwards.len();
            g.port_forwards.retain(|r| r.id != id);
            g.port_forwards.len() != before
        };
        if !removed {
            return Err(format!("port forward '{id}' not found"));
        }
        if let Err(e) = self.persist_and_apply().await {
            *self.config.write().expect("fw rollback") = prev;
            return Err(e);
        }
        tasks.record_instant("firewall.forward", format!("Removed port forward {id}"), id, true, "Port forward removed");
        tasks.notify_state_changed("networking");
        Ok(self.snapshot())
    }

    pub async fn reconcile_on_boot(&self) {
        let cfg = self.config.read().expect("fw read").clone();
        if (cfg.enabled || cfg.port_forwards.iter().any(|p| p.enabled))
            && let Err(e) = self.persist_and_apply().await
        {
            tracing::warn!("firewall boot reconcile failed: {e}");
        }
    }

    pub async fn apply_now(&self) -> Result<FirewallSnapshot, String> {
        self.persist_and_apply().await?;
        Ok(self.snapshot())
    }

    async fn persist_and_apply(&self) -> Result<(), String> {
        let cfg = self.config.read().expect("fw read").clone();
        if let Some(parent) = self.file_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
        fs::write(&self.file_path, json).map_err(|e| format!("failed to write firewall.json: {e}"))?;

        if !binary_exists("nft") {
            let msg = "nftables (nft) is not installed on this host — rules saved to disk only".to_string();
            *self.last_error.write().expect("fw err") = Some(msg);
            return Ok(());
        }

        let script = render_nft_ruleset(&cfg);
        let res = apply_nft_script(&script).await;
        match res {
            Ok(()) => {
                *self.last_error.write().expect("fw err") = None;
                Ok(())
            }
            Err(e) => {
                *self.last_error.write().expect("fw err") = Some(e.clone());
                Err(e)
            }
        }
    }
}

fn protocols_overlap(a: &str, b: &str) -> bool {
    a == "both" || b == "both" || a == b
}

fn validate_port_spec(port: &str) -> Result<String, String> {
    let trimmed = port.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if let Some((lo, hi)) = trimmed.split_once('-') {
        let a: u16 = lo.trim().parse().map_err(|_| format!("invalid start port '{lo}'"))?;
        let b: u16 = hi.trim().parse().map_err(|_| format!("invalid end port '{hi}'"))?;
        if a == 0 || b < a {
            return Err(format!("invalid port range '{trimmed}'"));
        }
        return Ok(format!("{a}-{b}"));
    }
    let p: u16 = trimmed.parse().map_err(|_| format!("invalid port '{trimmed}'"))?;
    if p == 0 {
        return Err("port must be 1..=65535".into());
    }
    Ok(p.to_string())
}

fn validate_cidr_opt(cidr: &str) -> Result<String, String> {
    let trimmed = cidr.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let (ip_str, prefix_opt) = match trimmed.split_once('/') {
        Some((ip, p)) => (ip, Some(p)),
        None => (trimmed, None),
    };
    let ip: Ipv4Addr = ip_str
        .parse()
        .map_err(|_| format!("invalid IPv4 source '{trimmed}'"))?;
    if let Some(p_str) = prefix_opt {
        let prefix: u8 = p_str
            .parse()
            .map_err(|_| format!("invalid CIDR prefix '/{p_str}'"))?;
        if prefix > 32 {
            return Err(format!("CIDR prefix '/{prefix}' exceeds /32"));
        }
        Ok(format!("{ip}/{prefix}"))
    } else {
        Ok(ip.to_string())
    }
}

fn validate_firewall_rule(rule: &mut FirewallRule) -> Result<(), String> {
    rule.direction = rule.direction.trim().to_ascii_lowercase();
    if !matches!(rule.direction.as_str(), "input" | "forward") {
        return Err("direction must be 'input' or 'forward'".into());
    }
    rule.action = rule.action.trim().to_ascii_lowercase();
    if !matches!(rule.action.as_str(), "accept" | "drop" | "reject") {
        return Err("action must be 'accept', 'drop', or 'reject'".into());
    }
    rule.protocol = rule.protocol.trim().to_ascii_lowercase();
    if !matches!(rule.protocol.as_str(), "tcp" | "udp" | "both" | "icmp") {
        return Err("protocol must be 'tcp', 'udp', 'both', or 'icmp'".into());
    }
    rule.port = if rule.protocol == "icmp" {
        String::new()
    } else {
        validate_port_spec(&rule.port)?
    };
    rule.source_cidr = validate_cidr_opt(&rule.source_cidr)?;
    rule.comment = rule.comment.trim().chars().take(80).collect();
    Ok(())
}

fn validate_port_forward(pf: &mut PortForwardRule) -> Result<(), String> {
    pf.protocol = pf.protocol.trim().to_ascii_lowercase();
    if !matches!(pf.protocol.as_str(), "tcp" | "udp" | "both") {
        return Err("protocol must be 'tcp', 'udp', or 'both'".into());
    }
    if pf.external_port == 0 || pf.target_port == 0 {
        return Err("ports must be between 1 and 65535".into());
    }
    let ip: Ipv4Addr = pf
        .target_ip
        .trim()
        .parse()
        .map_err(|_| format!("invalid target IPv4 '{}'", pf.target_ip))?;
    pf.target_ip = ip.to_string();
    pf.comment = pf.comment.trim().chars().take(80).collect();
    Ok(())
}

/// Render an idempotent, isolated `nftables` ruleset for Klyro (`inet klyro_fw` + `ip klyro_nat`).
pub fn render_nft_ruleset(cfg: &FirewallConfig) -> String {
    let mut out = String::new();
    for legacy in ["inet nexus_fw", "ip nexus_nat", "inet nexus_wg", "ip nexus_wg_nat"] {
        out.push_str(&format!("add table {legacy}\ndelete table {legacy}\n"));
    }
    let has_forwards = cfg.port_forwards.iter().any(|p| p.enabled);

    if cfg.enabled || has_forwards {
        let policy = if cfg.enabled && cfg.default_input_policy == "drop" {
            "drop"
        } else {
            "accept"
        };
        out.push_str("add table inet klyro_fw\n");
        out.push_str("flush table inet klyro_fw\n");
        out.push_str("table inet klyro_fw {\n");
        out.push_str("  chain input {\n");
        out.push_str(&format!("    type filter hook input priority 0; policy {policy};\n"));
        out.push_str("    iif \"lo\" accept\n");
        out.push_str("    ct state established,related accept\n");
        out.push_str("    ip protocol icmp accept\n");
        out.push_str("    ip6 nexthdr ipv6-icmp accept\n");
        if policy == "drop" {
            // Lockout-safety: always permit SDN bridge, WireGuard VPN, SSH, HTTP/HTTPS, Klyro gRPC,
            // and DHCP/DNS requests arriving on Klyro VLAN/isolated bridges (`br-*`).
            out.push_str("    iifname \"nxbr0\" accept\n");
            out.push_str("    iifname \"wg0\" accept\n");
            out.push_str("    iifname { \"br-*\", \"vlan*\" } udp dport { 53, 67 } accept\n");
            out.push_str("    iifname { \"br-*\", \"vlan*\" } tcp dport 53 accept\n");
            out.push_str("    tcp dport { 22, 80, 443, 50051 } accept\n");
        }
        if cfg.enabled {
            for r in cfg.rules.iter().filter(|r| r.enabled && r.direction == "input") {
                for line in render_rule_lines(r) {
                    out.push_str("    ");
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
        out.push_str("  }\n");

        out.push_str("  chain forward {\n");
        out.push_str("    type filter hook forward priority 0; policy accept;\n");
        out.push_str("    ct state established,related accept\n");
        if cfg.enabled {
            for r in cfg.rules.iter().filter(|r| r.enabled && r.direction == "forward") {
                for line in render_rule_lines(r) {
                    out.push_str("    ");
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
        out.push_str("  }\n");
        out.push_str("}\n");
    } else {
        out.push_str("add table inet klyro_fw\n");
        out.push_str("delete table inet klyro_fw\n");
    }

    if has_forwards {
        out.push_str("add table ip klyro_nat\n");
        out.push_str("flush table ip klyro_nat\n");
        out.push_str("table ip klyro_nat {\n");
        out.push_str("  chain prerouting {\n");
        out.push_str("    type nat hook prerouting priority dstnat; policy accept;\n");
        for pf in cfg.port_forwards.iter().filter(|p| p.enabled) {
            let protos: &[&str] = if pf.protocol == "both" {
                &["tcp", "udp"]
            } else {
                &[pf.protocol.as_str()]
            };
            for proto in protos {
                out.push_str(&format!(
                    "    iifname != \"nxbr0\" {proto} dport {} dnat to {}:{}\n",
                    pf.external_port, pf.target_ip, pf.target_port
                ));
            }
        }
        out.push_str("  }\n");
        out.push_str("  chain postrouting {\n");
        out.push_str("    type nat hook postrouting priority srcnat; policy accept;\n");
        out.push_str("    ip daddr 10.88.0.0/16 masquerade\n");
        out.push_str("  }\n");
        out.push_str("}\n");
    } else {
        out.push_str("add table ip klyro_nat\n");
        out.push_str("delete table ip klyro_nat\n");
    }

    out
}

fn render_rule_lines(r: &FirewallRule) -> Vec<String> {
    let mut lines = Vec::new();
    let src = if r.source_cidr.is_empty() {
        String::new()
    } else {
        format!("ip saddr {} ", r.source_cidr)
    };
    let verdict = match r.action.as_str() {
        "drop" => "drop",
        "reject" => "reject",
        _ => "accept",
    };
    if r.protocol == "icmp" {
        lines.push(format!("{src}ip protocol icmp {verdict}"));
        return lines;
    }
    let protos: &[&str] = if r.protocol == "both" {
        &["tcp", "udp"]
    } else {
        &[r.protocol.as_str()]
    };
    for proto in protos {
        if r.port.is_empty() {
            lines.push(format!("{src}meta l4proto {proto} {verdict}"));
        } else {
            lines.push(format!("{src}{proto} dport {} {verdict}", r.port));
        }
    }
    lines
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
            .map_err(|e| format!("failed writing nft ruleset: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("nft wait failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("nft exited with {}", out.status)
        } else {
            err
        });
    }
    Ok(())
}

fn is_ufw_active() -> bool {
    std::process::Command::new("systemctl")
        .args(["is-active", "ufw"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_nft_with_lockout_guard_and_dnat() {
        let cfg = FirewallConfig {
            enabled: true,
            default_input_policy: "drop".into(),
            rules: vec![FirewallRule {
                id: "fw-1".into(),
                direction: "input".into(),
                action: "accept".into(),
                protocol: "both".into(),
                port: "25565".into(),
                source_cidr: "10.0.0.0/8".into(),
                comment: "Minecraft".into(),
                enabled: true,
                created_at_ms: 0,
            }],
            port_forwards: vec![PortForwardRule {
                id: "pf-1".into(),
                protocol: "tcp".into(),
                external_port: 25565,
                target_ip: "10.88.0.12".into(),
                target_port: 25565,
                workload_id: Some("mc-server".into()),
                comment: "MC".into(),
                enabled: true,
                created_at_ms: 0,
            }],
        };
        let nft = render_nft_ruleset(&cfg);
        assert!(nft.contains("policy drop;"));
        assert!(nft.contains("tcp dport { 22, 80, 443, 50051 } accept"));
        assert!(nft.contains("ip saddr 10.0.0.0/8 tcp dport 25565 accept"));
        assert!(nft.contains("ip saddr 10.0.0.0/8 udp dport 25565 accept"));
        assert!(nft.contains("dnat to 10.88.0.12:25565"));
    }

    #[test]
    fn validates_ports_and_cidrs() {
        assert_eq!(validate_port_spec("60000-60100").unwrap(), "60000-60100");
        assert!(validate_port_spec("0").is_err());
        assert!(validate_port_spec("900-800").is_err());
        assert_eq!(validate_cidr_opt("192.168.1.0/24").unwrap(), "192.168.1.0/24");
        assert!(validate_cidr_opt("192.168.1.0/33").is_err());
    }
}
