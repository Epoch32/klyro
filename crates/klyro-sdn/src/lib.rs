pub mod dns;
pub mod dnsmasq;
pub mod ipam;

pub use dns::{SplitDnsServer, SplitDnsZone, build_a_query, handle_dns_packet};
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
    use tokio::net::UdpSocket;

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

    #[tokio::test]
    async fn split_dns_resolves_offload_wildcard_and_workloads_over_udp() {
        let zone = SplitDnsZone::new(Ipv4Addr::new(10, 88, 0, 1));
        zone.register("jellyfin.oci.klyro", Ipv4Addr::new(10, 88, 0, 10));

        let server = SplitDnsServer::bind("127.0.0.1:0".parse().unwrap(), zone)
            .await
            .unwrap();
        let dns_addr = server.local_addr().unwrap();
        tokio::spawn(async move { server.run().await });

        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut resp = [0u8; 512];

        // 1. Wildcard *.offload.klyro -> bridge gateway 10.88.0.1
        client
            .send_to(&build_a_query(0x1234, "s3.offload.klyro"), dns_addr)
            .await
            .unwrap();
        let (n, _) = client.recv_from(&mut resp).await.unwrap();
        assert_eq!(&resp[0..2], &[0x12, 0x34]);
        assert_eq!(&resp[n - 4..n], &[10, 88, 0, 1]);

        // 2. Registered workload -> 10.88.0.10
        client
            .send_to(&build_a_query(0x5678, "jellyfin.oci.klyro"), dns_addr)
            .await
            .unwrap();
        let (n, _) = client.recv_from(&mut resp).await.unwrap();
        assert_eq!(&resp[n - 4..n], &[10, 88, 0, 10]);

        // 3. Unknown host -> NXDOMAIN (RCODE 3)
        client
            .send_to(&build_a_query(0x9999, "missing.klyro"), dns_addr)
            .await
            .unwrap();
        let _ = client.recv_from(&mut resp).await.unwrap();
        assert_eq!(resp[3] & 0x0f, 3);
    }
}
