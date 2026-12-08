use crate::SdnError;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Simple IPv4 CIDR allocator reserving `.0` (network), `.1` (bridge gateway/DNS), and broadcast.
#[derive(Debug, Clone)]
pub struct SubnetPool {
    network: u32,
    prefix_len: u8,
    gateway: Ipv4Addr,
    allocated: BTreeMap<String, Ipv4Addr>,
    used_ips: BTreeSet<Ipv4Addr>,
}

impl SubnetPool {
    pub fn parse_cidr(cidr: &str) -> Result<Self, SdnError> {
        let (ip_str, prefix_str) = cidr
            .split_once('/')
            .ok_or_else(|| SdnError::InvalidCidr(cidr.into()))?;
        let ip: Ipv4Addr = ip_str
            .parse()
            .map_err(|_| SdnError::InvalidCidr(cidr.into()))?;
        let prefix_len: u8 = prefix_str
            .parse()
            .map_err(|_| SdnError::InvalidCidr(cidr.into()))?;
        if !(8..=29).contains(&prefix_len) {
            return Err(SdnError::InvalidCidr(format!(
                "prefix /{prefix_len} out of supported range /8../29"
            )));
        }
        let mask = !0u32 << (32 - prefix_len);
        let network = u32::from(ip) & mask;
        let gateway = Ipv4Addr::from(network + 1);
        let mut used_ips = BTreeSet::new();
        used_ips.insert(gateway);
        Ok(Self {
            network,
            prefix_len,
            gateway,
            allocated: BTreeMap::new(),
            used_ips,
        })
    }

    pub fn gateway(&self) -> Ipv4Addr {
        self.gateway
    }

    pub fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    pub fn cidr(&self) -> String {
        format!("{}/{}", Ipv4Addr::from(self.network), self.prefix_len)
    }

    pub fn capacity(&self) -> u32 {
        (1u32 << (32 - self.prefix_len)).saturating_sub(3)
    }

    pub fn allocations(&self) -> BTreeMap<String, Ipv4Addr> {
        self.allocated.clone()
    }

    /// Returns `true` if `ip` is an allocatable host address inside this pool's subnet.
    pub fn contains_host(&self, ip: Ipv4Addr) -> bool {
        let host_count = 1u32 << (32 - self.prefix_len);
        let val = u32::from(ip);
        val >= self.network + 2 && val <= self.network + host_count - 2
    }

    /// Reserves a previously persisted IP for `owner_id` if valid and unclaimed by another owner.
    pub fn reserve(&mut self, owner_id: &str, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        if self.allocated.get(owner_id) == Some(&ip) {
            return Some(ip);
        }
        if !self.contains_host(ip) || self.used_ips.contains(&ip) {
            return None;
        }
        if let Some(prev) = self.allocated.insert(owner_id.to_string(), ip) {
            self.used_ips.remove(&prev);
        }
        self.used_ips.insert(ip);
        Some(ip)
    }

    pub fn allocate(&mut self, owner_id: &str) -> Result<Ipv4Addr, SdnError> {
        if let Some(&existing) = self.allocated.get(owner_id) {
            return Ok(existing);
        }
        let host_count = 1u32 << (32 - self.prefix_len);
        // Reserve .0 (network), .1 (gateway), and last (broadcast).
        for offset in 2..(host_count - 1) {
            let candidate = Ipv4Addr::from(self.network + offset);
            if self.used_ips.insert(candidate) {
                self.allocated.insert(owner_id.to_string(), candidate);
                return Ok(candidate);
            }
        }
        Err(SdnError::PoolExhausted)
    }

    pub fn release(&mut self, owner_id: &str) -> Option<Ipv4Addr> {
        let ip = self.allocated.remove(owner_id)?;
        self.used_ips.remove(&ip);
        Some(ip)
    }
}

type SavedAllocations = BTreeMap<String, BTreeMap<String, Ipv4Addr>>;

/// Multi-network thread-safe IPAM managing per-SDN subnets with optional disk persistence.
#[derive(Clone, Default)]
pub struct Ipam {
    pools: Arc<RwLock<BTreeMap<String, SubnetPool>>>,
    saved: Arc<RwLock<SavedAllocations>>,
    persist_path: Option<PathBuf>,
}

impl Ipam {
    /// Opens an IPAM backed by `path`, restoring any persisted per-network allocations.
    pub fn open(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let loaded: SavedAllocations = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            pools: Arc::new(RwLock::new(BTreeMap::new())),
            saved: Arc::new(RwLock::new(loaded)),
            persist_path: Some(path),
        }
    }

    fn persist_saved(&self, snapshot: &SavedAllocations) {
        let Some(path) = &self.persist_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(json) = serde_json::to_string_pretty(snapshot) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }

    pub fn register_network(&self, name: impl Into<String>, cidr: &str) -> Result<Ipv4Addr, SdnError> {
        let name = name.into();
        let mut pool = SubnetPool::parse_cidr(cidr)?;
        let gw = pool.gateway();

        let mut pools = self.pools.write().expect("ipam lock");
        if let Some(existing) = pools.get(&name)
            && existing.cidr() == pool.cidr()
        {
            return Ok(existing.gateway());
        }
        if let Some(saved_map) = self.saved.read().expect("ipam saved lock").get(&name) {
            for (owner, &ip) in saved_map {
                let _ = pool.reserve(owner, ip);
            }
        }
        pools.insert(name, pool);
        Ok(gw)
    }

    pub fn allocate(&self, network: &str, owner_id: &str) -> Result<(Ipv4Addr, u8, Ipv4Addr), SdnError> {
        let mut guard = self.pools.write().expect("ipam lock");
        let pool = guard
            .get_mut(network)
            .ok_or_else(|| SdnError::UnknownNetwork(network.to_string()))?;
        let was_new = !pool.allocated.contains_key(owner_id);
        let ip = pool.allocate(owner_id)?;
        let res = (ip, pool.prefix_len(), pool.gateway());
        drop(guard);

        if was_new {
            let snapshot = {
                let mut saved = self.saved.write().expect("ipam saved lock");
                saved
                    .entry(network.to_string())
                    .or_default()
                    .insert(owner_id.to_string(), ip);
                saved.clone()
            };
            self.persist_saved(&snapshot);
        }
        Ok(res)
    }

    pub fn release(&self, network: &str, owner_id: &str) -> Option<Ipv4Addr> {
        let removed = self
            .pools
            .write()
            .expect("ipam lock")
            .get_mut(network)?
            .release(owner_id);
        if removed.is_some() {
            let snapshot = {
                let mut saved = self.saved.write().expect("ipam saved lock");
                if let Some(net_map) = saved.get_mut(network) {
                    net_map.remove(owner_id);
                }
                saved.clone()
            };
            self.persist_saved(&snapshot);
        }
        removed
    }

    pub fn remove_network(&self, name: &str) -> bool {
        self.pools
            .write()
            .expect("ipam lock")
            .remove(name)
            .is_some()
    }

    pub fn snapshot(&self) -> BTreeMap<String, SubnetPool> {
        self.pools.read().expect("ipam lock").clone()
    }
}
