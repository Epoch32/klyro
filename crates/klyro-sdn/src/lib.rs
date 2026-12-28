pub mod dns;
pub mod dnsmasq;
pub mod ipam;

pub use dns::SplitDnsZone;
pub use dnsmasq::{
    ActiveDhcpLease, DnsSettings, DnsmasqManager, DnsmasqStatus, ExtraDhcpSubnet, StaticDhcpLease,
    WorkloadDnsHost, ensure_sdn_bridge, find_dnsmasq_binary, normalize_fqdn,
};
pub use ipam::{Ipam, SubnetPool};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum SdnError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid CIDR '{0}'")]
    InvalidCidr(String),

    #[error("unknown SDN network '{0}'")]
    UnknownNetwork(String),

    #[error("SDN subnet IP pool exhausted")]
    PoolExhausted,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn ipam_allocates_unique_ips_and_reuses_released() {
        let ipam = Ipam::default();
        let gw = ipam.register_network("sdn.default", "10.88.0.0/29").unwrap();
        assert_eq!(gw, Ipv4Addr::new(10, 88, 0, 1));

        let (ip1, prefix, _) = ipam.allocate("sdn.default", "jellyfin").unwrap();
        let (ip2, _, _) = ipam.allocate("sdn.default", "analytics").unwrap();
        assert_eq!(prefix, 29);
        assert_eq!(ip1, Ipv4Addr::new(10, 88, 0, 2));
        assert_eq!(ip2, Ipv4Addr::new(10, 88, 0, 3));
        // Idempotent re-allocation for same workload
        assert_eq!(ipam.allocate("sdn.default", "jellyfin").unwrap().0, ip1);

        ipam.release("sdn.default", "jellyfin");
        assert_eq!(ipam.allocate("sdn.default", "new_vm").unwrap().0, ip1);
    }

    #[test]
    fn ipam_persists_allocations_across_restarts() {
        let dir = std::env::temp_dir().join(format!("klyro-ipam-persist-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("ipam.json");
        let _ = std::fs::remove_file(&path);

        {
            let ipam = Ipam::open(&path);
            ipam.register_network("sdn.default", "10.88.0.0/24").unwrap();
            assert_eq!(ipam.allocate("sdn.default", "musl-test").unwrap().0, Ipv4Addr::new(10, 88, 0, 2));
            assert_eq!(ipam.allocate("sdn.default", "test").unwrap().0, Ipv4Addr::new(10, 88, 0, 3));
            assert_eq!(ipam.allocate("sdn.default", "test2").unwrap().0, Ipv4Addr::new(10, 88, 0, 4));
            ipam.release("sdn.default", "musl-test");
        }

        // Reopen after simulated restart: `test` and `test2` must retain .3 and .4
        let reopened = Ipam::open(&path);
        reopened.register_network("sdn.default", "10.88.0.0/24").unwrap();
        assert_eq!(reopened.allocate("sdn.default", "test").unwrap().0, Ipv4Addr::new(10, 88, 0, 3));
        assert_eq!(reopened.allocate("sdn.default", "test2").unwrap().0, Ipv4Addr::new(10, 88, 0, 4));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_dns_zone_and_dnsmasq_hostsdir_render() {
        let zone = SplitDnsZone::new(Ipv4Addr::new(10, 88, 0, 1));
        zone.register("jellyfin.oci.klyro", Ipv4Addr::new(10, 88, 0, 10));
        assert_eq!(zone.resolve("s3.offload.klyro"), Some(Ipv4Addr::new(10, 88, 0, 1)));
        assert_eq!(zone.resolve("jellyfin.oci.klyro"), Some(Ipv4Addr::new(10, 88, 0, 10)));
        assert_eq!(zone.resolve("missing.klyro"), None);

        let dir = std::env::temp_dir().join(format!("klyro-dnsmasq-render-{}", std::process::id()));
        let mgr = DnsmasqManager::new(&dir, "nxbr0", Ipv4Addr::new(10, 88, 0, 1), 24);
        let conf = mgr.render_conf();
        assert!(conf.contains("hostsdir="));
        assert!(conf.contains("hosts.d"));
        assert!(conf.contains("dhcp-hostsdir="));
        assert!(conf.contains("dhcp-hosts.d"));
        assert!(conf.contains("address=/.offload.klyro/10.88.0.1"));
        assert!(!conf.contains("addn-hosts="));
        assert!(!conf.contains("dhcp-hostsfile="));
    }
}
