mod process;
mod render;

pub use process::{ensure_sdn_bridge, find_dnsmasq_binary};
pub use render::normalize_fqdn;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Persistent internal DNS & bridge DHCP configuration stored in `<data_dir>/dns.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsSettings {
    #[serde(default = "default_domain")]
    pub domain: String,
    #[serde(default = "default_upstreams")]
    pub upstream_servers: Vec<String>,
    #[serde(default = "default_true")]
    pub enable_dhcp: bool,
    #[serde(default)]
    pub custom_records: BTreeMap<String, String>,
}

fn default_domain() -> String {
    "klyro".into()
}

fn default_upstreams() -> Vec<String> {
    vec!["1.1.1.1".into(), "8.8.8.8".into()]
}

fn default_true() -> bool {
    true
}

impl Default for DnsSettings {
    fn default() -> Self {
        Self {
            domain: default_domain(),
            upstream_servers: default_upstreams(),
            enable_dhcp: true,
            custom_records: BTreeMap::new(),
        }
    }
}

/// An extra router-managed VLAN / isolated bridge served by dnsmasq DNS & DHCP.
#[derive(Debug, Clone)]
pub struct ExtraDhcpSubnet {
    pub bridge: String,
    pub gateway: Ipv4Addr,
    pub prefix_len: u8,
    pub range_start: Option<Ipv4Addr>,
    pub range_end: Option<Ipv4Addr>,
    pub lease_time: String,
}

/// Static MAC -> IPv4 DHCP reservation managed via the router UI.
#[derive(Debug, Clone)]
pub struct StaticDhcpLease {
    pub mac: String,
    pub ip: Ipv4Addr,
    pub hostname: String,
}

/// A live lease entry parsed from dnsmasq's `dhcp.leases`.
#[derive(Debug, Clone, Serialize)]
pub struct ActiveDhcpLease {
    pub expires_epoch: u64,
    pub mac: String,
    pub ip: String,
    pub hostname: String,
    pub client_id: String,
}

/// A workload host entry synced into dnsmasq's `hosts` and `dhcp-hosts` files.
#[derive(Debug, Clone)]
pub struct WorkloadDnsHost {
    pub id: String,
    pub ip: Ipv4Addr,
    pub fqdn: String,
    pub mac: Option<String>,
}

/// Snapshot of live dnsmasq runtime status surfaced by `/v1/networking`.
#[derive(Debug, Clone, Serialize)]
pub struct DnsmasqStatus {
    pub installed: bool,
    pub running: bool,
    pub pid: Option<u32>,
    pub bridge: String,
    pub listen_ip: String,
    pub port: u16,
    pub domain: String,
    pub search_domains: Vec<String>,
    pub upstream_servers: Vec<String>,
    pub dhcp_enabled: bool,
    pub hosts_path: String,
    pub resolv_conf_path: String,
    pub last_error: Option<String>,
}

/// Manages a dedicated per-bridge `dnsmasq` (`dnsmasq-base`) process bound strictly
/// to the Klyro SDN bridge (`nxbr0`, `10.88.0.1:53`) so it never conflicts with host
/// `systemd-resolved` or `avahi-daemon`.
#[derive(Clone)]
pub struct DnsmasqManager {
    pub(crate) settings_path: PathBuf,
    pub(crate) run_dir: PathBuf,
    pub(crate) bridge: String,
    pub(crate) gateway: Ipv4Addr,
    pub(crate) prefix_len: u8,
    pub(crate) settings: Arc<RwLock<DnsSettings>>,
    pub(crate) extra_subnets: Arc<RwLock<Vec<ExtraDhcpSubnet>>>,
    pub(crate) static_leases: Arc<RwLock<Vec<StaticDhcpLease>>>,
    pub(crate) last_error: Arc<RwLock<Option<String>>>,
    pub(crate) sync_lock: Arc<tokio::sync::Mutex<()>>,
}

impl DnsmasqManager {
    pub fn new(
        data_dir: &Path,
        bridge: impl Into<String>,
        gateway: Ipv4Addr,
        prefix_len: u8,
    ) -> Self {
        let settings_path = data_dir.join("dns.json");
        let run_dir = data_dir.join("run").join("dns");
        let loaded = fs::read_to_string(&settings_path)
            .ok()
            .and_then(|s| serde_json::from_str::<DnsSettings>(&s).ok())
            .unwrap_or_default();

        Self {
            settings_path,
            run_dir,
            bridge: bridge.into(),
            gateway,
            prefix_len,
            settings: Arc::new(RwLock::new(loaded)),
            extra_subnets: Arc::new(RwLock::new(Vec::new())),
            static_leases: Arc::new(RwLock::new(Vec::new())),
            last_error: Arc::new(RwLock::new(None)),
            sync_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn gateway(&self) -> Ipv4Addr {
        self.gateway
    }

    pub fn bridge(&self) -> &str {
        &self.bridge
    }

    pub fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    pub fn resolv_conf_path(&self) -> PathBuf {
        self.run_dir.join("resolv.conf")
    }

    pub fn hosts_dir_path(&self) -> PathBuf {
        self.run_dir.join("hosts.d")
    }

    pub fn dhcp_hosts_dir_path(&self) -> PathBuf {
        self.run_dir.join("dhcp-hosts.d")
    }

    pub fn hosts_path(&self) -> PathBuf {
        self.hosts_dir_path().join("klyro.hosts")
    }

    pub fn dhcp_hosts_path(&self) -> PathBuf {
        self.dhcp_hosts_dir_path().join("klyro.dhcp-hosts")
    }

    pub fn conf_path(&self) -> PathBuf {
        self.run_dir.join("dnsmasq.conf")
    }

    pub fn pid_path(&self) -> PathBuf {
        self.run_dir.join("dnsmasq.pid")
    }

    pub fn settings(&self) -> DnsSettings {
        self.settings.read().expect("dns settings lock").clone()
    }

    pub fn set_router_dhcp(
        &self,
        subnets: Vec<ExtraDhcpSubnet>,
        leases: Vec<StaticDhcpLease>,
    ) {
        *self.extra_subnets.write().expect("extra subnets lock") = subnets;
        *self.static_leases.write().expect("static leases lock") = leases;
    }

    pub fn extra_subnets(&self) -> Vec<ExtraDhcpSubnet> {
        self.extra_subnets
            .read()
            .expect("extra subnets lock")
            .clone()
    }

    pub fn static_leases(&self) -> Vec<StaticDhcpLease> {
        self.static_leases
            .read()
            .expect("static leases lock")
            .clone()
    }

    /// Reads active dynamic & static DHCP leases from `<run_dir>/dhcp.leases`.
    pub fn read_active_leases(&self) -> Vec<ActiveDhcpLease> {
        let Ok(raw) = fs::read_to_string(self.run_dir.join("dhcp.leases")) else {
            return Vec::new();
        };
        raw.lines()
            .filter_map(|line| {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 4 {
                    return None;
                }
                Some(ActiveDhcpLease {
                    expires_epoch: cols[0].parse().unwrap_or(0),
                    mac: cols[1].to_string(),
                    ip: cols[2].to_string(),
                    hostname: if cols[3] == "*" {
                        String::new()
                    } else {
                        cols[3].to_string()
                    },
                    client_id: cols.get(4).copied().unwrap_or("").to_string(),
                })
            })
            .collect()
    }

    pub fn search_domains(&self) -> Vec<String> {
        let domain = self.settings().domain;
        vec![
            domain.clone(),
            format!("vm.{domain}"),
            format!("lxc.{domain}"),
            format!("oci.{domain}"),
        ]
    }

    /// Updates DNS domain, upstream resolvers, and DHCP toggle, persisting to disk.
    pub fn update_config(
        &self,
        domain: Option<String>,
        upstream_servers: Option<Vec<String>>,
        enable_dhcp: Option<bool>,
    ) -> Result<DnsSettings, String> {
        let mut next = self.settings();
        if let Some(d) = domain {
            let clean = normalize_fqdn(&d)?;
            if clean.contains(' ') || clean.is_empty() {
                return Err("domain must be a valid DNS label (e.g. 'klyro')".into());
            }
            next.domain = clean;
        }
        if let Some(servers) = upstream_servers {
            let mut validated = Vec::new();
            for s in servers {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.parse::<std::net::IpAddr>().is_err() {
                    return Err(format!("invalid upstream DNS IP address '{trimmed}'"));
                }
                if !validated.contains(&trimmed.to_string()) {
                    validated.push(trimmed.to_string());
                }
            }
            next.upstream_servers = validated;
        }
        if let Some(dhcp) = enable_dhcp {
            next.enable_dhcp = dhcp;
        }
        self.save_settings(&next)?;
        Ok(next)
    }

    /// Adds or updates a persistent custom A record (`fqdn` -> IPv4).
    /// Bare labels without a dot automatically get `.<domain>` appended.
    pub fn upsert_custom_record(
        &self,
        raw_fqdn: &str,
        raw_ip: &str,
    ) -> Result<(String, Ipv4Addr), String> {
        let ip: Ipv4Addr = raw_ip
            .trim()
            .parse()
            .map_err(|_| format!("invalid IPv4 address '{}'", raw_ip.trim()))?;
        let mut fqdn = normalize_fqdn(raw_fqdn)?;
        let mut next = self.settings();
        if !fqdn.contains('.') {
            fqdn = format!("{fqdn}.{}", next.domain);
        }
        next.custom_records.insert(fqdn.clone(), ip.to_string());
        self.save_settings(&next)?;
        Ok((fqdn, ip))
    }

    /// Removes a persistent custom DNS record. Returns true if it existed.
    pub fn remove_custom_record(&self, raw_fqdn: &str) -> Result<bool, String> {
        let key = raw_fqdn.trim().trim_end_matches('.').to_ascii_lowercase();
        let mut next = self.settings();
        let existed = next.custom_records.remove(&key).is_some();
        if existed {
            self.save_settings(&next)?;
        }
        Ok(existed)
    }

    fn save_settings(&self, next: &DnsSettings) -> Result<(), String> {
        if let Some(parent) = self.settings_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(next).map_err(|e| e.to_string())?;
        let tmp = self.settings_path.with_extension("json.part");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.settings_path).map_err(|e| e.to_string())?;
        *self.settings.write().expect("dns settings lock") = next.clone();
        Ok(())
    }

    pub(crate) fn set_error(&self, err: Option<String>) {
        *self.last_error.write().expect("dns error lock") = err;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_dnsmasq_conf_hosts_and_dhcp_leases() {
        let dir = std::env::temp_dir().join(format!("klyro-dnsmasq-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mgr = DnsmasqManager::new(&dir, "nxbr0", Ipv4Addr::new(10, 88, 0, 1), 24);
        let (fqdn, ip) = mgr.upsert_custom_record("nas", "192.168.1.50").unwrap();
        assert_eq!(fqdn, "nas.klyro");
        assert_eq!(ip, Ipv4Addr::new(192, 168, 1, 50));

        let workloads = vec![WorkloadDnsHost {
            id: "web_01".into(),
            ip: Ipv4Addr::new(10, 88, 0, 2),
            fqdn: "web-01.vm.klyro".into(),
            mac: Some("52:54:00:aa:bb:cc".into()),
        }];

        mgr.set_router_dhcp(
            vec![ExtraDhcpSubnet {
                bridge: "br-lab".into(),
                gateway: Ipv4Addr::new(10, 42, 90, 1),
                prefix_len: 24,
                range_start: None,
                range_end: None,
                lease_time: "12h".into(),
            }],
            vec![StaticDhcpLease {
                mac: "52:54:00:76:47:57".into(),
                ip: Ipv4Addr::new(10, 42, 90, 2),
                hostname: "babatesting".into(),
            }],
        );

        let conf = mgr.render_conf();
        assert!(conf.contains("interface=nxbr0"));
        assert!(conf.contains("interface=br-lab"));
        assert!(conf.contains("bind-dynamic"));
        assert!(conf.contains("address=/.offload.klyro/10.88.0.1"));
        assert!(conf.contains("dhcp-range=10.88.0.127,10.88.0.253,255.255.255.0,12h"));
        assert!(conf.contains("dhcp-range=set:br-lab,10.42.90.127,10.42.90.253,255.255.255.0,12h"));
        assert!(conf.contains("dhcp-option=tag:br-lab,option:router,10.42.90.1"));
        assert!(conf.contains("dhcp-option=option:domain-search,klyro,vm.klyro,lxc.klyro,oci.klyro"));

        let hosts = mgr.render_hosts(&workloads);
        assert!(hosts.contains("10.88.0.2 web-01 web-01.klyro web-01.vm.klyro"));
        assert!(hosts.contains("192.168.1.50 nas.klyro nas"));
        assert!(hosts.contains("10.42.90.2 babatesting babatesting.klyro"));

        let dhcp = mgr.render_dhcp_hosts(&workloads);
        assert!(dhcp.contains("52:54:00:aa:bb:cc,10.88.0.2,web-01"));
        assert!(dhcp.contains("52:54:00:76:47:57,10.42.90.2,babatesting"));

        let resolv = mgr.render_resolv_conf();
        assert!(resolv.contains("search klyro vm.klyro lxc.klyro oci.klyro"));
        assert!(resolv.contains("nameserver 10.88.0.1"));

        let _ = fs::remove_dir_all(&dir);
    }
}
