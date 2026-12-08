use super::now_unix_ms;
use crate::service::ControlService;
use crate::workloads::WorkloadState;
use std::collections::{BTreeMap, HashMap};
use std::ffi::CString;
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use tokio::io::unix::AsyncFd;
use tracing::{debug, info, warn};

const GRACE_AFTER_SLEEP_MS: u64 = 2_000;
const WAKE_TRIGGER_COOLDOWN: Duration = Duration::from_secs(4);
const ETH_P_ALL: u16 = 0x0003;
const ETH_TYPE_IPV4: u16 = 0x0800;
const ETH_TYPE_ARP: u16 = 0x0806;
const ETH_TYPE_VLAN: u16 = 0x8100;

#[derive(Debug, Clone)]
pub(crate) struct SleepingTarget {
    pub workload_id: String,
    pub slept_at_ms: u64,
}

/// Parses a raw Ethernet II frame (with optional single 802.1Q tag) and returns
/// `Some((target_ip, workload_id, reason))` if it should wake a sleeping workload.
/// Ignores non-request ARP replies, gratuitous ARP, and stale TCP ACK/FIN/RST packets.
pub(crate) fn match_wake_packet(
    frame: &[u8],
    targets: &HashMap<Ipv4Addr, SleepingTarget>,
) -> Option<(Ipv4Addr, String, &'static str)> {
    if frame.len() < 14 || targets.is_empty() {
        return None;
    }
    let mut eth_type = u16::from_be_bytes([frame[12], frame[13]]);
    let mut off = 14usize;
    if eth_type == ETH_TYPE_VLAN {
        if frame.len() < 18 {
            return None;
        }
        eth_type = u16::from_be_bytes([frame[16], frame[17]]);
        off = 18;
    }
    let payload = frame.get(off..)?;

    match eth_type {
        ETH_TYPE_ARP => {
            // Standard Ethernet + IPv4 ARP packet is 28 bytes.
            if payload.len() < 28 {
                return None;
            }
            let opcode = u16::from_be_bytes([payload[6], payload[7]]);
            if opcode != 1 {
                return None;
            }
            let spa = Ipv4Addr::new(payload[14], payload[15], payload[16], payload[17]);
            let tpa = Ipv4Addr::new(payload[24], payload[25], payload[26], payload[27]);
            if spa == tpa {
                return None;
            }
            targets
                .get(&tpa)
                .map(|t| (tpa, t.workload_id.clone(), "arp-request"))
        }
        ETH_TYPE_IPV4 => {
            if payload.len() < 20 || (payload[0] >> 4) != 4 {
                return None;
            }
            let ihl = ((payload[0] & 0x0f) as usize) * 4;
            if ihl < 20 || payload.len() < ihl {
                return None;
            }
            let dst = Ipv4Addr::new(payload[16], payload[17], payload[18], payload[19]);
            let target = targets.get(&dst)?;
            let proto = payload[9];
            let tp = &payload[ihl..];

            match proto {
                1 => {
                    // ICMP Echo Request (`ping`)
                    (tp.first().copied() == Some(8))
                        .then(|| (dst, target.workload_id.clone(), "icmp-ping"))
                }
                6 => {
                    // Fresh TCP SYN only (SYN=1, ACK=0) to ignore closing FIN/RST chatter.
                    (tp.len() >= 14 && (tp[13] & 0x12) == 0x02)
                        .then(|| (dst, target.workload_id.clone(), "tcp-syn"))
                }
                17 => {
                    (tp.len() >= 8).then(|| (dst, target.workload_id.clone(), "udp"))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Builds a classic Linux BPF (`SO_ATTACH_FILTER`) program matching ARP requests or IPv4
/// packets destined for any IP in `ips`. Falls back to broad EtherType filter if > 100 IPs.
#[cfg(target_os = "linux")]
pub(crate) fn build_wake_bpf(ips: &[Ipv4Addr]) -> Vec<libc::sock_filter> {
    let bpf_stmt = |code: u16, k: u32| libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let bpf_jump = |code: u16, k: u32, jt: u8, jf: u8| libc::sock_filter { code, jt, jf, k };

    const LDH_ABS: u16 = (libc::BPF_LD | libc::BPF_H | libc::BPF_ABS) as u16;
    const LDW_ABS: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const JMP_JEQ: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const RET_K: u16 = (libc::BPF_RET | libc::BPF_K) as u16;

    if ips.is_empty() || ips.len() > 100 {
        return vec![
            bpf_stmt(LDH_ABS, 12),
            bpf_jump(JMP_JEQ, u32::from(ETH_TYPE_ARP), 2, 0),
            bpf_jump(JMP_JEQ, u32::from(ETH_TYPE_IPV4), 1, 0),
            bpf_stmt(RET_K, 0),
            bpf_stmt(RET_K, 256),
        ];
    }

    let n = ips.len() as u8;
    let arp_idx: u8 = 3;
    let ipv4_idx: u8 = 7 + n;
    let drop_idx: u8 = 8 + 2 * n;
    let accept_idx: u8 = 9 + 2 * n;

    let mut prog = Vec::with_capacity(usize::from(accept_idx) + 1);
    // 0..2: EtherType dispatch
    prog.push(bpf_stmt(LDH_ABS, 12));
    prog.push(bpf_jump(JMP_JEQ, u32::from(ETH_TYPE_ARP), arp_idx - 2, 0));
    prog.push(bpf_jump(
        JMP_JEQ,
        u32::from(ETH_TYPE_IPV4),
        ipv4_idx - 3,
        drop_idx - 3,
    ));

    // 3..6+n: ARP Request (`opcode == 1` & TPA in `ips`)
    prog.push(bpf_stmt(LDH_ABS, 20));
    prog.push(bpf_jump(JMP_JEQ, 1, 0, drop_idx - 5));
    prog.push(bpf_stmt(LDW_ABS, 38));
    for (i, ip) in ips.iter().enumerate() {
        let cur = 6 + i as u8;
        prog.push(bpf_jump(
            JMP_JEQ,
            u32::from_be_bytes(ip.octets()),
            accept_idx - (cur + 1),
            0,
        ));
    }
    prog.push(bpf_stmt(RET_K, 0));

    // 7+n..7+2n: IPv4 (`dst_ip` in `ips`)
    prog.push(bpf_stmt(LDW_ABS, 30));
    for (i, ip) in ips.iter().enumerate() {
        let cur = 8 + n + i as u8;
        prog.push(bpf_jump(
            JMP_JEQ,
            u32::from_be_bytes(ip.octets()),
            accept_idx - (cur + 1),
            0,
        ));
    }

    // 8+2n: drop, 9+2n: accept
    prog.push(bpf_stmt(RET_K, 0));
    prog.push(bpf_stmt(RET_K, 256));
    prog
}

#[cfg(target_os = "linux")]
fn open_bridge_packet_socket(bridge: &str, ips: &[Ipv4Addr]) -> io::Result<AsyncFd<OwnedFd>> {
    let c_iface = CString::new(bridge)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid bridge name"))?;
    let ifindex = unsafe { libc::if_nametoindex(c_iface.as_ptr()) };
    if ifindex == 0 {
        return Err(io::Error::last_os_error());
    }

    let raw_fd = unsafe {
        libc::socket(
            libc::AF_PACKET,
            libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            i32::from(ETH_P_ALL.to_be()),
        )
    };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

    let mut prog = build_wake_bpf(ips);
    let fprog = libc::sock_fprog {
        len: prog.len() as u16,
        filter: prog.as_mut_ptr(),
    };
    let rc_bpf = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ATTACH_FILTER,
            (&fprog as *const libc::sock_fprog).cast(),
            std::mem::size_of::<libc::sock_fprog>() as libc::socklen_t,
        )
    };
    if rc_bpf < 0 {
        return Err(io::Error::last_os_error());
    }

    let sll = libc::sockaddr_ll {
        sll_family: libc::AF_PACKET as u16,
        sll_protocol: ETH_P_ALL.to_be(),
        sll_ifindex: ifindex as i32,
        sll_hatype: 0,
        sll_pkttype: 0,
        sll_halen: 0,
        sll_addr: [0; 8],
    };
    let rc_bind = unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&sll as *const libc::sockaddr_ll).cast(),
            std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
        )
    };
    if rc_bind < 0 {
        return Err(io::Error::last_os_error());
    }

    // Enable promiscuous mode on the bridge socket while sleeping targets exist so
    // unicast frames sent via a peer's STALE ARP cache (before broadcast ARP retry)
    // still reach the kernel cBPF filter at t=0s instead of waiting ~9s for DELAY/PROBE.
    let mreq = libc::packet_mreq {
        mr_ifindex: ifindex as i32,
        mr_type: libc::PACKET_MR_PROMISC as u16,
        mr_alen: 0,
        mr_address: [0; 8],
    };
    let rc_promisc = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_PACKET,
            libc::PACKET_ADD_MEMBERSHIP,
            (&mreq as *const libc::packet_mreq).cast(),
            std::mem::size_of::<libc::packet_mreq>() as libc::socklen_t,
        )
    };
    if rc_promisc < 0 {
        debug!(bridge = %bridge, "PACKET_MR_PROMISC skipped: {}", io::Error::last_os_error());
    }

    // Safety: `fd` is an owned non-blocking packet socket moved exclusively into `AsyncFd`.
    Ok(unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }?)
}

fn collect_sleeping_bridge_targets(
    svc: &ControlService,
) -> BTreeMap<String, HashMap<Ipv4Addr, SleepingTarget>> {
    let state = svc.raft.state();
    let mut by_bridge: BTreeMap<String, HashMap<Ipv4Addr, SleepingTarget>> = BTreeMap::new();

    for (id, wk) in &state.workloads {
        if svc.workloads.refresh_entry(id).state != WorkloadState::Sleeping {
            continue;
        }
        if !svc.workloads.sleep_policy(id).wake_on_packet {
            continue;
        }
        let Ok(plan) = svc.workloads.plan(id, wk) else {
            continue;
        };
        let slept_at_ms = svc
            .workloads
            .read_sleep_meta(id)
            .map(|m| m.slept_at_ms)
            .unwrap_or(0);
        let target = SleepingTarget {
            workload_id: id.clone(),
            slept_at_ms,
        };
        by_bridge
            .entry(plan.bridge)
            .or_default()
            .insert(plan.ip, target.clone());
        for nic in plan.extra_nics {
            by_bridge
                .entry(nic.bridge)
                .or_default()
                .insert(nic.ip, target.clone());
        }
    }
    by_bridge
}

async fn drain_bridge_socket(
    afd: &AsyncFd<OwnedFd>,
    targets: &HashMap<Ipv4Addr, SleepingTarget>,
    svc: &ControlService,
    cooldowns: &mut HashMap<String, Instant>,
) -> io::Result<()> {
    let mut buf = [0u8; 256];
    let mut guard = afd.readable().await?;
    let res = guard.try_io(|inner| {
        for _ in 0..64 {
            let n = unsafe {
                libc::recv(
                    inner.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            if n < 0 {
                // MUST return Err(WouldBlock) so Tokio's AsyncFdReadyGuard::try_io
                // clears the edge-triggered readiness flag instead of spinning forever.
                return Err(io::Error::last_os_error());
            }
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            }
            let frame = &buf[..n as usize];
            if let Some((ip, wid, reason)) = match_wake_packet(frame, targets) {
                let now_ms = now_unix_ms();
                if let Some(t) = targets.get(&ip)
                    && now_ms.saturating_sub(t.slept_at_ms) < GRACE_AFTER_SLEEP_MS
                {
                    continue;
                }
                let on_cooldown = cooldowns
                    .get(&wid)
                    .is_some_and(|t| t.elapsed() < WAKE_TRIGGER_COOLDOWN);
                if on_cooldown {
                    continue;
                }
                cooldowns.insert(wid.clone(), Instant::now());
                info!(workload = %wid, target_ip = %ip, trigger = reason, "wake-on-packet triggered");
                let svc_wake = svc.clone();
                tokio::spawn(async move {
                    if let Err(e) = svc_wake.wake_workload_op(&wid).await {
                        warn!(workload = %wid, "wake-on-packet failed: {e:?}");
                    }
                });
            }
        }
        Ok(())
    });
    match res {
        Ok(inner_res) => inner_res,
        Err(_would_block) => Ok(()),
    }
}

/// Watches SDN/VLAN bridge interfaces with an `AF_PACKET` + kernel cBPF filter whenever at least
/// one workload is sleeping with `wake_on_packet` enabled, waking it on `ping` (ICMP/ARP),
/// TCP SYN, or UDP traffic aimed at its IP.
pub fn spawn_wake_packet_guardian(svc: ControlService) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = svc;
        return;
    }

    #[cfg(target_os = "linux")]
    tokio::spawn(async move {
        let mut sockets: BTreeMap<String, (Vec<Ipv4Addr>, AsyncFd<OwnedFd>)> = BTreeMap::new();
        let mut cooldowns: HashMap<String, Instant> = HashMap::new();
        let mut perm_warned = false;
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            let targets_by_bridge = collect_sleeping_bridge_targets(&svc);

            // Close sockets for bridges with no remaining sleeping targets.
            sockets.retain(|br, _| targets_by_bridge.contains_key(br));

            // Open or refresh cBPF socket filters whenever target IP set on a bridge changes.
            for (bridge, targets) in &targets_by_bridge {
                let mut ips: Vec<Ipv4Addr> = targets.keys().copied().collect();
                ips.sort();
                let needs_reopen = sockets
                    .get(bridge)
                    .map(|(cur_ips, _)| cur_ips != &ips)
                    .unwrap_or(true);
                if needs_reopen {
                    match open_bridge_packet_socket(bridge, &ips) {
                        Ok(afd) => {
                            sockets.insert(bridge.clone(), (ips, afd));
                        }
                        Err(e) => {
                            if e.raw_os_error() == Some(libc::EPERM) {
                                if !perm_warned {
                                    debug!("wake-on-packet disabled without CAP_NET_RAW ({e})");
                                    perm_warned = true;
                                }
                            } else {
                                debug!(bridge = %bridge, "failed to attach wake-on-packet filter: {e}");
                            }
                            sockets.remove(bridge);
                        }
                    }
                }
            }

            if sockets.is_empty() {
                tokio::select! {
                    _ = ticker.tick() => {}
                    _ = svc.workloads.sleep_notify.notified() => {}
                }
                continue;
            }

            // Poll active sockets cleanly until next sleep/wake state change or tick.
            let ready_bridge: Option<String> = {
                let step = futures_util::future::select_all(sockets.iter().map(|(br, (_, afd))| {
                    Box::pin(async move {
                        let res = afd.readable().await;
                        (br.clone(), res.map(|mut g| g.retain_ready()))
                    })
                }));

                tokio::select! {
                    _ = ticker.tick() => None,
                    _ = svc.workloads.sleep_notify.notified() => None,
                    ((br, _), _, _) = step => Some(br),
                }
            };

            if let Some(br) = ready_bridge
                && let (Some((_, afd)), Some(targets)) =
                    (sockets.get(&br), targets_by_bridge.get(&br))
                && let Err(e) = drain_bridge_socket(afd, targets, &svc, &mut cooldowns).await
            {
                debug!(bridge = %br, "wake-on-packet read error: {e}");
                sockets.remove(&br);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target_map(ip: Ipv4Addr, wid: &str) -> HashMap<Ipv4Addr, SleepingTarget> {
        let mut m = HashMap::new();
        m.insert(
            ip,
            SleepingTarget {
                workload_id: wid.into(),
                slept_at_ms: 0,
            },
        );
        m
    }

    fn eth_header(ether_type: u16) -> Vec<u8> {
        let mut buf = vec![0xff; 6];
        buf.extend_from_slice(&[0x02, 0x11, 0x22, 0x33, 0x44, 0x55]);
        buf.extend_from_slice(&ether_type.to_be_bytes());
        buf
    }

    #[test]
    fn matches_arp_request_and_ignores_arp_reply_or_gratuitous() {
        let vm_ip = Ipv4Addr::new(10, 88, 0, 5);
        let map = target_map(vm_ip, "web_vm");

        let mut frame = eth_header(ETH_TYPE_ARP);
        // hw=1, proto=0x0800, hlen=6, plen=4, op=1 (Request)
        frame.extend_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
        frame.extend_from_slice(&[0xaa; 6]); // sha
        frame.extend_from_slice(&[10, 88, 0, 1]); // spa
        frame.extend_from_slice(&[0x00; 6]); // tha
        frame.extend_from_slice(&[10, 88, 0, 5]); // tpa

        let matched = match_wake_packet(&frame, &map).unwrap();
        assert_eq!(matched, (vm_ip, "web_vm".into(), "arp-request"));

        // Change opcode to 2 (ARP reply) -> must ignore
        frame[14 + 7] = 2;
        assert_eq!(match_wake_packet(&frame, &map), None);

        // Gratuitous ARP (spa == tpa, op == 1) -> must ignore
        frame[14 + 7] = 1;
        frame[14 + 14..14 + 18].copy_from_slice(&[10, 88, 0, 5]);
        assert_eq!(match_wake_packet(&frame, &map), None);
    }

    #[test]
    fn matches_icmp_ping_and_tcp_syn_and_ignores_tcp_ack_fin() {
        let vm_ip = Ipv4Addr::new(10, 88, 0, 9);
        let map = target_map(vm_ip, "db_vm");

        // ICMP Echo Request
        let mut icmp = eth_header(ETH_TYPE_IPV4);
        icmp.extend_from_slice(&[
            0x45, 0, 0, 28, 0, 1, 0, 0, 64, 1, 0, 0, // IPv4 proto=1
            10, 88, 0, 1, // src
            10, 88, 0, 9, // dst
            8, 0, 0, 0, 0, 1, 0, 1, // ICMP Echo Request (type=8)
        ]);
        assert_eq!(
            match_wake_packet(&icmp, &map),
            Some((vm_ip, "db_vm".into(), "icmp-ping"))
        );

        // ICMP Echo Reply (type=0) -> ignore
        icmp[14 + 20] = 0;
        assert_eq!(match_wake_packet(&icmp, &map), None);

        // TCP SYN (flags=0x02) -> match; TCP FIN/ACK (0x11) -> ignore
        let mut tcp = eth_header(ETH_TYPE_IPV4);
        tcp.extend_from_slice(&[
            0x45, 0, 0, 40, 0, 1, 0, 0, 64, 6, 0, 0, // IPv4 proto=6
            10, 88, 0, 1, 10, 88, 0, 9, // src/dst
            0x12, 0x34, 0x00, 0x16, 0, 0, 0, 1, 0, 0, 0, 0, 0x50, 0x02, 0xff, 0xff, 0, 0, 0, 0,
        ]);
        assert_eq!(
            match_wake_packet(&tcp, &map),
            Some((vm_ip, "db_vm".into(), "tcp-syn"))
        );
        tcp[14 + 20 + 13] = 0x11; // FIN + ACK
        assert_eq!(match_wake_packet(&tcp, &map), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cbpf_jump_offsets_stay_within_program_bounds() {
        let prog = build_wake_bpf(&[Ipv4Addr::new(10, 88, 0, 2), Ipv4Addr::new(10, 88, 0, 9)]);
        for (i, insn) in prog.iter().enumerate() {
            if (insn.code & libc::BPF_JMP as u16) == libc::BPF_JMP as u16 {
                assert!(i + 1 + usize::from(insn.jt) < prog.len());
                assert!(i + 1 + usize::from(insn.jf) < prog.len());
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn async_fd_clears_readiness_on_would_block_without_spinning() {
        let mut fds = [0i32; 2];
        let rc = unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
                fds.as_mut_ptr(),
            )
        };
        assert_eq!(rc, 0);
        let rx = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let tx = unsafe { OwnedFd::from_raw_fd(fds[1]) };

        let afd = unsafe { AsyncFd::register_with_interest(rx, tokio::io::Interest::READABLE) }.unwrap();
        let msg = b"wake";
        let sent = unsafe { libc::send(tx.as_raw_fd(), msg.as_ptr().cast(), msg.len(), 0) };
        assert_eq!(sent, 4);

        let mut guard = afd.readable().await.unwrap();
        let res: Result<io::Result<usize>, _> = guard.try_io(|inner| {
            let mut buf = [0u8; 16];
            let n1 = unsafe {
                libc::recv(inner.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
            };
            assert_eq!(n1, 4);
            let n2 = unsafe {
                libc::recv(inner.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
            };
            assert!(n2 < 0);
            Err(io::Error::last_os_error())
        });
        assert!(res.is_err(), "try_io must observe WouldBlock and clear readiness");

        // Subsequent readable().await must park cleanly instead of spinning immediately.
        let timed = tokio::time::timeout(Duration::from_millis(30), afd.readable()).await;
        assert!(timed.is_err(), "AsyncFd should stay parked with no data");
    }
}
