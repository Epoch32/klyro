pub mod bridge;
pub mod dns;
pub mod dnsmasq;
pub mod ipam;

pub use bridge::{BridgeSpec, SystemCmd, execute_cmds, plan_bridge_setup, plan_tap_attach};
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

    #[error("network command failed (exit {code}): {cmd}")]
    CommandFailed { cmd: String, code: i32 },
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

    #[test]
    fn bridge_plan_includes_vlan_and_nat_rules() {
        let cmds = plan_bridge_setup(&BridgeSpec {
            name: "nxbr0".into(),
            gateway: Ipv4Addr::new(10, 88, 0, 1),
            prefix_len: 24,
            vlan_id: Some(100),
            enable_nat: true,
        });
        assert!(cmds.iter().any(|c| c.program == "bridge"));
        assert!(cmds.iter().any(|c| c.program == "nft"));
    }
}
