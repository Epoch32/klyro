use crate::SdnError;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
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

/// Multi-network thread-safe IPAM managing per-SDN subnets.
#[derive(Clone, Default)]
pub struct Ipam {
    pools: Arc<RwLock<BTreeMap<String, SubnetPool>>>,
}

impl Ipam {
    pub fn register_network(&self, name: impl Into<String>, cidr: &str) -> Result<Ipv4Addr, SdnError> {
        let pool = SubnetPool::parse_cidr(cidr)?;
        let gw = pool.gateway();
        self.pools
            .write()
            .expect("ipam lock")
            .insert(name.into(), pool);
        Ok(gw)
    }

    pub fn allocate(&self, network: &str, owner_id: &str) -> Result<(Ipv4Addr, u8, Ipv4Addr), SdnError> {
        let mut guard = self.pools.write().expect("ipam lock");
        let pool = guard
            .get_mut(network)
            .ok_or_else(|| SdnError::UnknownNetwork(network.to_string()))?;
        let ip = pool.allocate(owner_id)?;
        Ok((ip, pool.prefix_len(), pool.gateway()))
    }

    pub fn release(&self, network: &str, owner_id: &str) -> Option<Ipv4Addr> {
        self.pools
            .write()
            .expect("ipam lock")
            .get_mut(network)?
            .release(owner_id)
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
