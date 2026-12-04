use crate::SdnError;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, RwLock};
use tokio::net::UdpSocket;
use tracing::debug;

/// In-memory split-DNS zone answering `*.offload.nexus` and workload `<name>.<kind>.nexus` A records.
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
        if normalized == "offload.nexus" || normalized.ends_with(".offload.nexus") {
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

/// Minimal RFC 1035 UDP DNS server bound to Nexus bridge gateways.
pub struct SplitDnsServer {
    socket: UdpSocket,
    zone: SplitDnsZone,
}

impl SplitDnsServer {
    pub async fn bind(addr: SocketAddr, zone: SplitDnsZone) -> Result<Self, SdnError> {
        let socket = UdpSocket::bind(addr).await?;
        Ok(Self { socket, zone })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, SdnError> {
        Ok(self.socket.local_addr()?)
    }

    pub async fn run(&self) {
        let mut buf = [0u8; 512];
        while let Ok((len, peer)) = self.socket.recv_from(&mut buf).await {
            if let Some(resp) = handle_dns_packet(&buf[..len], &self.zone) {
                let _ = self.socket.send_to(&resp, peer).await;
            } else {
                debug!("ignoring malformed DNS packet from {peer}");
            }
        }
    }
}

/// Parses an RFC 1035 DNS question and builds an A-record response (or NXDOMAIN).
pub fn handle_dns_packet(packet: &[u8], zone: &SplitDnsZone) -> Option<Vec<u8>> {
    if packet.len() < 12 {
        return None;
    }
    let tx_id = &packet[0..2];
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]);
    if qdcount == 0 {
        return None;
    }

    let (qname, qend) = parse_qname(packet, 12)?;
    if qend + 4 > packet.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([packet[qend], packet[qend + 1]]);
    let qclass = u16::from_be_bytes([packet[qend + 2], packet[qend + 3]]);
    let question_slice = &packet[12..qend + 4];

    let resolved = if qtype == 1 && qclass == 1 {
        zone.resolve(&qname)
    } else {
        None
    };

    let mut out = Vec::with_capacity(packet.len() + 16);
    out.extend_from_slice(tx_id);
    if let Some(ip) = resolved {
        // QR=1, AA=1, RD=1, RCODE=0 (NOERROR)
        out.extend_from_slice(&[0x85, 0x00]);
        out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
        out.extend_from_slice(&1u16.to_be_bytes()); // ANCOUNT
        out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
        out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
        out.extend_from_slice(question_slice);
        // Answer: pointer to offset 12 (0xC00C), TYPE A (1), CLASS IN (1), TTL 30s, RDLEN 4
        out.extend_from_slice(&[0xC0, 0x0C, 0x00, 0x01, 0x00, 0x01]);
        out.extend_from_slice(&30u32.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&ip.octets());
    } else {
        // QR=1, AA=1, RCODE=3 (NXDOMAIN)
        out.extend_from_slice(&[0x85, 0x03]);
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(question_slice);
    }
    Some(out)
}

fn parse_qname(packet: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    loop {
        let len = *packet.get(offset)? as usize;
        offset += 1;
        if len == 0 {
            break;
        }
        if len > 63 || offset + len > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[offset..offset + len]).ok()?;
        labels.push(label);
        offset += len;
    }
    Some((labels.join("."), offset))
}

/// Builds a minimal RFC 1035 A-record query packet (useful for health probes and tests).
pub fn build_a_query(tx_id: u16, fqdn: &str) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&[0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    for label in fqdn.trim_end_matches('.').split('.') {
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QTYPE A
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS IN
    pkt
}
