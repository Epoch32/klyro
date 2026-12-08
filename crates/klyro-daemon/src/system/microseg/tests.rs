use super::*;

fn mk_flow(src: &str, dst: &str, proto: &str, dport: u16, bytes: u64) -> ConntrackFlow {
    ConntrackFlow {
        protocol: proto.into(),
        state: "ESTABLISHED".into(),
        ttl_secs: 120,
        src_ip: src.into(),
        src_port: Some(45123),
        dst_ip: dst.into(),
        dst_port: Some(dport),
        reply_src: dst.into(),
        reply_dst: src.into(),
        nat_active: false,
        packets: 10,
        bytes,
    }
}

#[test]
fn ingests_conntrack_flows_learns_locks_down_and_flags_violations() {
    let dir = std::env::temp_dir().join(format!("klyro-microseg-test-{}", now_unix_ms()));
    let _ = std::fs::create_dir_all(&dir);
    let mgr = MicrosegManager::open(&dir);

    let endpoints = vec![
        WorkloadEndpoint { workload_id: "immich".into(), ip: "10.88.0.10".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "postgres".into(), ip: "10.88.0.11".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "nas".into(), ip: "10.88.0.12".into(), quarantined: false },
    ];

    mgr.set_mode(MicrosegMode::Learning, Some(true)).unwrap();
    let viols = mgr.ingest_flows(&endpoints, &[mk_flow("10.88.0.10", "10.88.0.11", "tcp", 5432, 4096)]);
    assert!(viols.is_empty());
    assert_eq!(mgr.config().observed.len(), 1);
    assert_eq!(mgr.config().observed[0].status, FlowStatus::Observed);

    // Lock down learned flows into Enforce mode
    let added = mgr.lockdown_observed(true).unwrap();
    assert_eq!(added, 1);
    assert_eq!(mgr.config().mode, MicrosegMode::Enforce);
    assert_eq!(mgr.config().observed[0].status, FlowStatus::Allowed);

    // Unexpected lateral flow from immich -> nas:445 triggers a violation
    let lateral = mgr.ingest_flows(&endpoints, &[mk_flow("10.88.0.10", "10.88.0.12", "tcp", 445, 512)]);
    assert_eq!(lateral.len(), 1);
    assert_eq!(lateral[0].action_taken, "blocked");
    assert_eq!(lateral[0].dst_workload, "nas");

    // Approving the violation creates an allow rule and resolves it
    let rule = mgr.allow_violation(&lateral[0].id).unwrap();
    assert_eq!(rule.dst_port, 445);
    assert!(mgr.config().violations.iter().all(|v| v.resolved));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renders_identity_nft_ruleset_with_quarantine_and_enforce() {
    let endpoints = vec![
        WorkloadEndpoint { workload_id: "app".into(), ip: "10.88.0.20".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "db".into(), ip: "10.88.0.21".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "rogue".into(), ip: "10.88.0.22".into(), quarantined: true },
    ];
    let cfg = MicrosegConfig {
        mode: MicrosegMode::Enforce,
        quarantined: vec!["rogue".into()],
        rules: vec![MicrosegPolicyRule {
            id: "r1".into(),
            src_workload: "app".into(),
            dst_workload: "db".into(),
            protocol: "tcp".into(),
            dst_port: 5432,
            comment: "Postgres".into(),
            enabled: true,
            learned: true,
            created_at_ms: 0,
        }],
        ..Default::default()
    };

    let inet = nft::render_inet_ruleset(&cfg, &endpoints);
    assert!(inet.contains("table inet klyro_microseg"));
    assert!(inet.contains("ip saddr 10.88.0.22 log prefix \"klyro-zt-quarantine: \""));
    assert!(inet.contains("ip saddr 10.88.0.20 ip daddr 10.88.0.21 tcp dport 5432 accept"));
    assert!(inet.contains("ip saddr @managed_ips ip daddr @managed_ips log prefix \"klyro-zt-drop: \""));

    let br = nft::render_bridge_ruleset(&cfg, &endpoints);
    assert!(br.contains("table bridge klyro_microseg_br"));
    assert!(br.contains("ct state established,related accept"));
    assert!(br.contains("ip saddr 10.88.0.21 ip daddr 10.88.0.20 tcp sport 5432 accept"));

    let br_no_ct = nft::render_bridge_ruleset_with_ct(&cfg, &endpoints, false);
    assert!(!br_no_ct.contains("ct state"));
    assert!(br_no_ct.contains("ip saddr 10.88.0.21 ip daddr 10.88.0.20 tcp sport 5432 accept"));
}

#[test]
fn renders_bridge_conntrack_in_learning_and_audit_and_deletes_when_off() {
    let endpoints = vec![
        WorkloadEndpoint { workload_id: "vm1".into(), ip: "10.88.0.3".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "vm2".into(), ip: "10.88.0.4".into(), quarantined: false },
    ];
    for mode in [MicrosegMode::Learning, MicrosegMode::Audit] {
        let cfg = MicrosegConfig {
            mode,
            ..Default::default()
        };
        let br = nft::render_bridge_ruleset(&cfg, &endpoints);
        assert!(br.contains("table bridge klyro_microseg_br"));
        assert!(br.contains("ct state new,established,related accept"));
        assert!(!br.contains("ip saddr @managed_ips ip daddr @managed_ips drop"));
    }

    let off_cfg = MicrosegConfig {
        mode: MicrosegMode::Off,
        ..Default::default()
    };
    let br_off = nft::render_bridge_ruleset(&off_cfg, &endpoints);
    assert!(br_off.contains("delete table bridge klyro_microseg_br"));
}

#[test]
fn ingests_icmp_ping_flow_between_vms_in_audit_mode() {
    let dir = std::env::temp_dir().join(format!("klyro-microseg-icmp-test-{}", now_unix_ms()));
    let _ = std::fs::create_dir_all(&dir);
    let mgr = MicrosegManager::open(&dir);
    mgr.set_mode(MicrosegMode::Audit, Some(true)).unwrap();

    let endpoints = vec![
        WorkloadEndpoint { workload_id: "test".into(), ip: "10.88.0.3".into(), quarantined: false },
        WorkloadEndpoint { workload_id: "test2".into(), ip: "10.88.0.4".into(), quarantined: false },
    ];

    let parsed = crate::system::router::diagnostics::parse_nf_conntrack_line(
        "ipv4     2 icmp     1 29 src=10.88.0.3 dst=10.88.0.4 type=8 code=0 id=575 src=10.88.0.4 dst=10.88.0.3 type=0 code=0 id=575 mark=0 zone=0 use=2",
    )
    .expect("parse icmp conntrack line");

    let viols = mgr.ingest_flows(&endpoints, &[parsed]);
    assert_eq!(viols.len(), 1);
    assert_eq!(viols[0].src_workload, "test");
    assert_eq!(viols[0].dst_workload, "test2");
    assert_eq!(viols[0].protocol, "icmp");
    assert_eq!(viols[0].dst_port, 0);
    assert_eq!(mgr.config().observed.len(), 1);
    assert_eq!(mgr.config().observed[0].id, "test->test2:icmp:0");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parses_proc_net_arp_ignoring_incomplete_entries() {
    let raw = "\
IP address       HW type     Flags       HW address            Mask     Device
10.88.0.3        0x1         0x2         52:54:00:AF:D0:71     *        nxbr0
10.88.0.4        0x1         0x2         52:54:00:9c:23:35     *        nxbr0
10.88.0.9        0x1         0x0         00:00:00:00:00:00     *        nxbr0
";
    let map = parse_proc_net_arp(raw);
    assert_eq!(map.get("52:54:00:af:d0:71").map(String::as_str), Some("10.88.0.3"));
    assert_eq!(map.get("52:54:00:9c:23:35").map(String::as_str), Some("10.88.0.4"));
    assert!(!map.contains_key("00:00:00:00:00:00"));
}
