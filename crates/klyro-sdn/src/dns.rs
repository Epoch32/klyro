use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};

/// In-memory split-DNS zone tracking `*.offload.klyro` and workload `<name>.<kind>.klyro` A records
/// for `/v1/networking` inspection and dnsmasq `hosts.d` generation.
#[derive(Clone)]
pub struct SplitDnsZone {
    offload_gateway: Ipv4Addr,
    records: Arc<RwLock<BTreeMap<String, Ipv4Addr>>>,
}

impl SplitDnsZone {
    pub fn new(offload_gateway: Ipv4Addr) -> Self {
        Self {
            offload_gateway,
            records: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn register(&self, fqdn: impl Into<String>, ip: Ipv4Addr) {
        let normalized = fqdn.into().trim_end_matches('.').to_ascii_lowercase();
        self.records
            .write()
            .expect("dns zone lock")
            .insert(normalized, ip);
    }

    pub fn remove(&self, fqdn: &str) {
        let normalized = fqdn.trim_end_matches('.').to_ascii_lowercase();
        self.records
            .write()
            .expect("dns zone lock")
            .remove(&normalized);
    }

    pub fn resolve(&self, fqdn: &str) -> Option<Ipv4Addr> {
        let normalized = fqdn.trim_end_matches('.').to_ascii_lowercase();
        if let Some(&ip) = self.records.read().expect("dns zone lock").get(&normalized) {
            return Some(ip);
        }
        if normalized == "offload.klyro" || normalized.ends_with(".offload.klyro") {
            return Some(self.offload_gateway);
        }
        None
    }

    pub fn offload_gateway(&self) -> Ipv4Addr {
        self.offload_gateway
    }

    pub fn snapshot(&self) -> BTreeMap<String, Ipv4Addr> {
        self.records.read().expect("dns zone lock").clone()
    }
}
