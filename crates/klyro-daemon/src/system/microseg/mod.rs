//! Learning-Mode Zero-Trust Microsegmentation: observes live east-west `nf_conntrack`
//! workload flows, promotes learned flows into identity-based `nftables` rules, flags
//! unexpected lateral movement via Alert Hub, and supports instant workload quarantine.

pub mod nft;
pub mod types;

pub use types::{
    AddMicrosegRuleRequest, FlowStatus, MicrosegConfig, MicrosegMode, MicrosegOverview,
    MicrosegPolicyRule, MicrosegStats, MicrosegViolation, ObservedFlow, WorkloadEndpoint,
};

use crate::service::ControlService;
use crate::system::alerts::AlertSeverity;
use crate::system::host::binary_exists;
use crate::system::now_unix_ms;
use crate::system::router::diagnostics::{ConntrackFlow, read_all_conntrack_flows};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tracing::warn;

const MAX_OBSERVED_FLOWS: usize = 500;
const MAX_VIOLATIONS: usize = 200;
const VIOLATION_DEDUP_MS: u64 = 60_000;

#[derive(Clone)]
pub struct MicrosegManager {
    file_path: PathBuf,
    config: Arc<RwLock<MicrosegConfig>>,
    last_error: Arc<RwLock<Option<String>>>,
    violation_dedup: Arc<RwLock<HashMap<String, u64>>>,
}

impl MicrosegManager {
    pub fn open(data_dir: &Path) -> Self {
        let file_path = data_dir.join("microseg.json");
        let loaded: MicrosegConfig = klyro_core::util::load_json_or_default(&file_path);
        Self {
            file_path,
            config: Arc::new(RwLock::new(loaded)),
            last_error: Arc::new(RwLock::new(None)),
            violation_dedup: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn persist_locked(&self, cfg: &MicrosegConfig) -> Result<(), String> {
        klyro_core::util::save_json_atomic(&self.file_path, cfg, None)
    }

    pub fn config(&self) -> MicrosegConfig {
        self.config.read().expect("microseg read").clone()
    }

    pub fn overview(&self, endpoints: Vec<WorkloadEndpoint>) -> MicrosegOverview {
        let cfg = self.config();
        let last_error = self.last_error.read().expect("microseg err").clone();
        let nft_installed = binary_exists("nft");
        let nft_preview = nft::render_combined_preview(&cfg, &endpoints);
        let applied = nft_installed
            && (cfg.mode == MicrosegMode::Enforce || !cfg.quarantined.is_empty())
            && last_error.is_none();
        let stats = MicrosegStats {
            total_endpoints: endpoints.len(),
            allowed_rules: cfg.rules.iter().filter(|r| r.enabled).count(),
            observed_flows: cfg.observed.len(),
            active_violations: cfg.violations.iter().filter(|v| !v.resolved).count(),
            quarantined_count: cfg.quarantined.len(),
        };
        MicrosegOverview {
            config: cfg,
            endpoints,
            stats,
            nft_installed,
            applied,
            last_error,
            nft_preview,
        }
    }

    pub fn set_mode(
        &self,
        mode: MicrosegMode,
        alert_on_violation: Option<bool>,
    ) -> Result<MicrosegConfig, String> {
        let mut cfg = self.config.write().expect("microseg write");
        cfg.mode = mode;
        if let Some(alert) = alert_on_violation {
            cfg.alert_on_violation = alert;
        }
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)?;
        Ok(cfg.clone())
    }

    pub fn add_rule(&self, req: AddMicrosegRuleRequest) -> Result<MicrosegPolicyRule, String> {
        let src = validate_workload_selector(&req.src_workload)?;
        let dst = validate_workload_selector(&req.dst_workload)?;
        let proto = validate_protocol(&req.protocol)?;
        let port = if proto == "icmp" { 0 } else { req.dst_port };
        let comment: String = req.comment.trim().chars().take(120).collect();

        let mut cfg = self.config.write().expect("microseg write");
        if cfg.rules.iter().any(|r| {
            r.src_workload == src
                && r.dst_workload == dst
                && r.protocol == proto
                && r.dst_port == port
        }) {
            return Err("an identical microsegmentation rule already exists".into());
        }
        let now = now_unix_ms();
        let rule = MicrosegPolicyRule {
            id: format!("zt-{now}-{}", cfg.rules.len()),
            src_workload: src,
            dst_workload: dst,
            protocol: proto,
            dst_port: port,
            comment,
            enabled: true,
            learned: false,
            created_at_ms: now,
        };
        cfg.rules.push(rule.clone());
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)?;
        Ok(rule)
    }

    pub fn toggle_rule(&self, id: &str, enabled: bool) -> Result<(), String> {
        let mut cfg = self.config.write().expect("microseg write");
        let rule = cfg
            .rules
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("microseg rule '{id}' not found"))?;
        rule.enabled = enabled;
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)
    }

    pub fn delete_rule(&self, id: &str) -> Result<(), String> {
        let mut cfg = self.config.write().expect("microseg write");
        let before = cfg.rules.len();
        cfg.rules.retain(|r| r.id != id);
        if cfg.rules.len() == before {
            return Err(format!("microseg rule '{id}' not found"));
        }
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)
    }

    /// Promotes all observed east-west flows into identity-based allow rules and switches mode.
    pub fn lockdown_observed(&self, enforce: bool) -> Result<usize, String> {
        let mut cfg = self.config.write().expect("microseg write");
        let now = now_unix_ms();
        let mut added = 0usize;
        let snapshot: Vec<ObservedFlow> = cfg.observed.clone();
        for flow in snapshot {
            if is_flow_allowed(&cfg.rules, &flow.src_workload, &flow.dst_workload, &flow.protocol, flow.dst_port) {
                continue;
            }
            cfg.rules.push(MicrosegPolicyRule {
                id: format!("zt-learn-{now}-{added}"),
                src_workload: flow.src_workload,
                dst_workload: flow.dst_workload,
                protocol: flow.protocol,
                dst_port: flow.dst_port,
                comment: "Learned from live traffic".into(),
                enabled: true,
                learned: true,
                created_at_ms: now,
            });
            added += 1;
        }
        cfg.mode = if enforce {
            MicrosegMode::Enforce
        } else {
            MicrosegMode::Audit
        };
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)?;
        Ok(added)
    }

    /// Converts a recorded violation into an identity allow rule and marks matching violations resolved.
    pub fn allow_violation(&self, violation_id: &str) -> Result<MicrosegPolicyRule, String> {
        let mut cfg = self.config.write().expect("microseg write");
        let viol = cfg
            .violations
            .iter()
            .find(|v| v.id == violation_id)
            .cloned()
            .ok_or_else(|| format!("violation '{violation_id}' not found"))?;
        let now = now_unix_ms();
        let rule = MicrosegPolicyRule {
            id: format!("zt-allow-{now}"),
            src_workload: viol.src_workload.clone(),
            dst_workload: viol.dst_workload.clone(),
            protocol: viol.protocol.clone(),
            dst_port: viol.dst_port,
            comment: "Approved from unexpected flow alert".into(),
            enabled: true,
            learned: false,
            created_at_ms: now,
        };
        if !is_flow_allowed(
            &cfg.rules,
            &rule.src_workload,
            &rule.dst_workload,
            &rule.protocol,
            rule.dst_port,
        ) {
            cfg.rules.push(rule.clone());
        }
        for v in &mut cfg.violations {
            if v.src_workload == viol.src_workload
                && v.dst_workload == viol.dst_workload
                && v.protocol == viol.protocol
                && v.dst_port == viol.dst_port
            {
                v.resolved = true;
            }
        }
        recompute_observed_statuses(&mut cfg);
        self.persist_locked(&cfg)?;
        Ok(rule)
    }

    pub fn set_quarantine(&self, workload_id: &str, quarantined: bool) -> Result<bool, String> {
        let id = validate_workload_id(workload_id)?;
        let mut cfg = self.config.write().expect("microseg write");
        if quarantined {
            if !cfg.quarantined.iter().any(|q| q == &id) {
                cfg.quarantined.push(id);
            }
        } else {
            cfg.quarantined.retain(|q| q != &id);
        }
        self.persist_locked(&cfg)?;
        Ok(quarantined)
    }

    pub fn clear_observed(&self) -> Result<(), String> {
        let mut cfg = self.config.write().expect("microseg write");
        cfg.observed.clear();
        self.persist_locked(&cfg)
    }

    pub fn clear_violations(&self) -> Result<(), String> {
        let mut cfg = self.config.write().expect("microseg write");
        cfg.violations.clear();
        self.persist_locked(&cfg)
    }

    /// Maps raw kernel conntrack flows to workload identities, updates the observed flow map,
    /// and returns any newly raised unexpected-flow violations for alerting.
    pub fn ingest_flows(
        &self,
        endpoints: &[WorkloadEndpoint],
        flows: &[ConntrackFlow],
    ) -> Vec<MicrosegViolation> {
        let ip_to_wk: BTreeMap<&str, &str> = endpoints
            .iter()
            .map(|e| (e.ip.as_str(), e.workload_id.as_str()))
            .collect();
        let now = now_unix_ms();
        let mut cfg = self.config.write().expect("microseg write");
        if cfg.mode == MicrosegMode::Off {
            return Vec::new();
        }

        let mut new_violations = Vec::new();
        let mut dirty = false;

        for flow in flows {
            let (Some(&src_wk), Some(&dst_wk)) = (
                ip_to_wk.get(flow.src_ip.as_str()),
                ip_to_wk.get(flow.dst_ip.as_str()),
            ) else {
                continue;
            };
            if src_wk == dst_wk {
                continue;
            }
            let proto = match flow.protocol.as_str() {
                "tcp" | "udp" | "icmp" => flow.protocol.as_str(),
                _ => continue,
            };
            let dst_port = if proto == "icmp" {
                0
            } else {
                flow.dst_port.unwrap_or(0)
            };
            let flow_id = format!("{src_wk}->{dst_wk}:{proto}:{dst_port}");
            let allowed = is_flow_allowed(&cfg.rules, src_wk, dst_wk, proto, dst_port);
            let status = if allowed {
                FlowStatus::Allowed
            } else if cfg.mode == MicrosegMode::Learning {
                FlowStatus::Observed
            } else {
                FlowStatus::Unexpected
            };

            if let Some(existing) = cfg.observed.iter_mut().find(|o| o.id == flow_id) {
                existing.last_seen_ms = now;
                existing.hits = existing.hits.saturating_add(1);
                existing.bytes = existing.bytes.max(flow.bytes);
                existing.status = status;
            } else {
                cfg.observed.push(ObservedFlow {
                    id: flow_id.clone(),
                    src_workload: src_wk.to_string(),
                    dst_workload: dst_wk.to_string(),
                    protocol: proto.to_string(),
                    dst_port,
                    first_seen_ms: now,
                    last_seen_ms: now,
                    hits: 1,
                    bytes: flow.bytes,
                    status,
                });
            }
            dirty = true;

            if status == FlowStatus::Unexpected {
                let should_emit = {
                    let mut dedup = self.violation_dedup.write().expect("microseg dedup");
                    match dedup.get(&flow_id) {
                        Some(&prev) if now.saturating_sub(prev) < VIOLATION_DEDUP_MS => false,
                        _ => {
                            dedup.insert(flow_id.clone(), now);
                            true
                        }
                    }
                };
                if should_emit {
                    let viol = MicrosegViolation {
                        id: format!("viol-{now}-{}", cfg.violations.len()),
                        ts_ms: now,
                        src_workload: src_wk.to_string(),
                        dst_workload: dst_wk.to_string(),
                        protocol: proto.to_string(),
                        dst_port,
                        action_taken: if cfg.mode == MicrosegMode::Enforce {
                            "blocked".into()
                        } else {
                            "audited".into()
                        },
                        resolved: false,
                    };
                    cfg.violations.insert(0, viol.clone());
                    new_violations.push(viol);
                }
            }
        }

        if cfg.observed.len() > MAX_OBSERVED_FLOWS {
            cfg.observed.sort_by_key(|a| std::cmp::Reverse(a.last_seen_ms));
            cfg.observed.truncate(MAX_OBSERVED_FLOWS);
        }
        if cfg.violations.len() > MAX_VIOLATIONS {
            cfg.violations.truncate(MAX_VIOLATIONS);
        }
        if dirty {
            let _ = self.persist_locked(&cfg);
        }
        new_violations
    }

    pub fn set_last_error(&self, err: Option<String>) {
        *self.last_error.write().expect("microseg err") = err;
    }
}

fn is_flow_allowed(
    rules: &[MicrosegPolicyRule],
    src_wk: &str,
    dst_wk: &str,
    proto: &str,
    dst_port: u16,
) -> bool {
    rules.iter().filter(|r| r.enabled).any(|r| {
        let src_ok = r.src_workload == "*" || r.src_workload == src_wk;
        let dst_ok = r.dst_workload == "*" || r.dst_workload == dst_wk;
        let proto_ok = r.protocol == proto || (r.protocol == "both" && matches!(proto, "tcp" | "udp"));
        let port_ok = r.dst_port == 0 || r.dst_port == dst_port;
        src_ok && dst_ok && proto_ok && port_ok
    })
}

fn recompute_observed_statuses(cfg: &mut MicrosegConfig) {
    for o in &mut cfg.observed {
        let allowed = is_flow_allowed(
            &cfg.rules,
            &o.src_workload,
            &o.dst_workload,
            &o.protocol,
            o.dst_port,
        );
        o.status = if allowed {
            FlowStatus::Allowed
        } else if matches!(cfg.mode, MicrosegMode::Audit | MicrosegMode::Enforce) {
            FlowStatus::Unexpected
        } else {
            FlowStatus::Observed
        };
    }
}

fn validate_workload_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!("invalid workload identifier '{raw}'"));
    }
    Ok(trimmed.to_string())
}

fn validate_workload_selector(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed == "*" {
        return Ok("*".into());
    }
    validate_workload_id(trimmed)
}

fn validate_protocol(raw: &str) -> Result<String, String> {
    let p = raw.trim().to_ascii_lowercase();
    if !matches!(p.as_str(), "tcp" | "udp" | "both" | "icmp") {
        return Err(format!("invalid protocol '{raw}' (expected tcp, udp, both, or icmp)"));
    }
    Ok(p)
}

/// Parses `/proc/net/arp` into a lowercase `mac -> ipv4` lookup map for complete neighbor entries.
pub(crate) fn parse_proc_net_arp(raw: &str) -> BTreeMap<String, String> {
    let mut mac_to_ip = BTreeMap::new();
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Columns: IP address | HW type | Flags | HW address | Mask | Device
        if cols.len() < 6 {
            continue;
        }
        let ip = cols[0];
        let flags = cols[2];
        let mac = cols[3].to_ascii_lowercase();
        if flags == "0x0"
            || mac == "00:00:00:00:00:00"
            || ip.parse::<std::net::Ipv4Addr>().is_err()
        {
            continue;
        }
        mac_to_ip.entry(mac).or_insert_with(|| ip.to_string());
    }
    mac_to_ip
}

/// Resolves live workload ID -> SDN IP endpoints for microsegmentation,
/// preferring active DHCP leases and kernel ARP MAC->IP entries over IPAM fallbacks.
pub fn resolve_workload_endpoints(svc: &ControlService) -> Vec<WorkloadEndpoint> {
    let quarantined = svc.microseg.config().quarantined;
    let hosts = svc.workload_dns_hosts();
    let leases = svc.dnsmasq.read_active_leases();
    let arp_map = std::fs::read_to_string("/proc/net/arp")
        .map(|raw| parse_proc_net_arp(&raw))
        .unwrap_or_default();
    let mut seen = BTreeMap::new();
    for h in hosts {
        // Keep primary NIC per workload (extra NICs use `<id>-nic1` suffix).
        if h.id.contains("-nic") {
            continue;
        }
        let mac_str = h.mac.as_deref().unwrap_or("");
        let live_ip = crate::http_api::workload_ops::match_dhcp_lease(&leases, &h.id, &h.fqdn, mac_str)
            .filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
            .or_else(|| {
                (!mac_str.is_empty())
                    .then(|| arp_map.get(&mac_str.to_ascii_lowercase()).cloned())
                    .flatten()
            })
            .unwrap_or_else(|| h.ip.to_string());
        seen.entry(h.id.clone()).or_insert(WorkloadEndpoint {
            quarantined: quarantined.iter().any(|q| q == &h.id),
            workload_id: h.id,
            ip: live_ip,
        });
    }
    seen.into_values().collect()
}

/// Reconciles live `nftables` microsegmentation tables with current workload IPs and policies.
pub async fn reconcile_microseg(svc: &ControlService) -> Result<MicrosegOverview, String> {
    let endpoints = resolve_workload_endpoints(svc);
    let cfg = svc.microseg.config();
    match nft::apply_microseg_nft(&cfg, &endpoints).await {
        Ok(()) => {
            svc.microseg.set_last_error(None);
            Ok(svc.microseg.overview(endpoints))
        }
        Err(e) => {
            svc.microseg.set_last_error(Some(e.clone()));
            Err(e)
        }
    }
}

/// Performs one conntrack learning/audit scan tick and dispatches Alert Hub notifications.
pub async fn scan_microseg_once(svc: &ControlService) -> Vec<MicrosegViolation> {
    let endpoints = resolve_workload_endpoints(svc);
    let flows = read_all_conntrack_flows().await;
    let violations = svc.microseg.ingest_flows(&endpoints, &flows);
    let alert_enabled = svc.microseg.config().alert_on_violation;
    if alert_enabled {
        for v in &violations {
            let severity = if v.action_taken == "blocked" {
                AlertSeverity::Critical
            } else {
                AlertSeverity::Warning
            };
            let port_part = if v.dst_port > 0 {
                format!(":{}", v.dst_port)
            } else {
                String::new()
            };
            svc.alerts
                .emit(
                    "microseg",
                    &format!("zt:{}:{}:{}:{}", v.src_workload, v.dst_workload, v.protocol, v.dst_port),
                    severity,
                    format!("Zero-Trust {} east-west flow", v.action_taken),
                    format!(
                        "Unexpected lateral flow '{}' -> '{}' ({}{port_part}) was {}.",
                        v.src_workload, v.dst_workload, v.protocol, v.action_taken
                    ),
                )
                .await;
        }
    }
    violations
}

/// Background monitor: samples conntrack flows every 10s and auto-reconciles nftables
/// whenever workload IPs drift.
pub fn spawn_microseg_monitor(svc: ControlService) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        let mut last_reconcile_sig: Option<String> = None;
        loop {
            interval.tick().await;
            let cfg = svc.microseg.config();
            let active_nft = cfg.mode != MicrosegMode::Off || !cfg.quarantined.is_empty();
            if active_nft {
                let endpoints = resolve_workload_endpoints(&svc);
                let ep_sig: String = endpoints
                    .iter()
                    .map(|e| format!("{}={}", e.workload_id, e.ip))
                    .collect::<Vec<_>>()
                    .join(",");
                let sig = format!(
                    "{}|{}|{}",
                    cfg.mode.as_str(),
                    cfg.quarantined.join(","),
                    ep_sig
                );
                if last_reconcile_sig.as_deref() != Some(sig.as_str()) {
                    last_reconcile_sig = Some(sig);
                    if let Err(err) = reconcile_microseg(&svc).await {
                        warn!("microseg nft reconcile skipped: {err}");
                    }
                }
            } else {
                last_reconcile_sig = None;
            }
            if cfg.mode != MicrosegMode::Off {
                let before_obs = cfg.observed.len();
                let viols = scan_microseg_once(&svc).await;
                let after_obs = svc.microseg.config().observed.len();
                if !viols.is_empty() || after_obs != before_obs {
                    svc.tasks.notify_state_changed("networking");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests;
