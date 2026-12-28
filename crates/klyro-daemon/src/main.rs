use anyhow::Result;
use clap::Parser;
use klyro_daemon::{
    DaemonConfig, build_http_router, build_live_media_router, build_live_s3_router,
    control_server, grpc_server_builder, init_control_service,
};
use klyro_sdn::SplitDnsServer;
use std::net::SocketAddr;
use std::path::PathBuf;
use tracing::{info, warn};

#[derive(Debug, Parser)]
#[command(name = "klyrod", version, about = "Klyro control-plane and offload daemon")]
struct Args {
    #[arg(long, default_value_t = 1)]
    node_id: u64,

    #[arg(long, default_value = ".klyro/data")]
    data_dir: PathBuf,

    #[arg(long, default_value = "127.0.0.1:50051")]
    grpc_listen: SocketAddr,

    #[arg(long, default_value = "127.0.0.1:8080")]
    http_listen: SocketAddr,

    #[arg(long, default_value = "127.0.0.1:9000")]
    s3_listen: SocketAddr,

    #[arg(long, default_value = "127.0.0.1:8081")]
    media_listen: SocketAddr,

    #[arg(long, default_value = "127.0.0.1:5354")]
    dns_listen: SocketAddr,

    /// Join an existing cluster by registering with a seed leader's gRPC URL instead of bootstrapping a new cluster.
    #[arg(long)]
    join: Option<String>,

    /// Disable mTLS on the gRPC listener (development only).
    #[arg(long)]
    insecure: bool,

    /// Seed N simulated cluster nodes in `/v1/cluster/nodes` when `--insecure` is set (for UI testing).
    #[arg(long, default_value_t = 0)]
    demo_nodes: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "klyrod=info,klyro_daemon=info".into()),
        )
        .init();

    let args = Args::parse();
    let cfg = DaemonConfig {
        node_id: args.node_id,
        data_dir: args.data_dir,
        grpc_listen: args.grpc_listen,
        insecure: args.insecure,
        bootstrap_self: args.join.is_none(),
        demo_nodes: args.demo_nodes,
    };

    let (svc, pki) = init_control_service(&cfg).await?;
    let raft_rpc_svc = svc.raft.rpc_server();

    // Start automated encrypted workload backup scheduler, hourly S3 storage meter & boot orchestrator
    klyro_daemon::system::spawn_backup_scheduler(svc.clone());
    klyro_daemon::system::spawn_replication_scheduler(svc.data_dir.clone(), svc.tasks.clone());
    klyro_daemon::system::spawn_storage_meter(svc.clone());
    klyro_daemon::system::spawn_boot_orchestrator(svc.clone());
    svc.metrics_history.spawn_sampler();
    svc.syslog.start_if_enabled();
    klyro_daemon::system::spawn_ups_guardian(svc.clone());
    klyro_daemon::system::spawn_ddns_scheduler(svc.data_dir.clone(), svc.vault.clone());
    klyro_daemon::system::spawn_alert_evaluator(svc.clone());
    klyro_daemon::system::spawn_sandbox_reaper(svc.clone());
    klyro_daemon::system::spawn_db_branch_reaper(svc.clone());
    klyro_daemon::system::spawn_microseg_monitor(svc.clone());
    klyro_daemon::system::spawn_sleep_guardian(svc.clone());
    klyro_daemon::system::spawn_wake_packet_guardian(svc.clone());
    klyro_daemon::system::spawn_embedded_ingress(svc.clone(), args.http_listen);

    // 1. REST status/health API
    let http_router = build_http_router(svc.clone());
    let http_addr = args.http_listen;
    tokio::spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::bind(http_addr).await {
            info!("HTTP status API listening on http://{http_addr}");
            let _ = axum::serve(listener, http_router).await;
        }
    });

    // 2. Live S3 Object Storage Gateway (localhost + SDN nxbr0 10.88.0.1 for guest workloads)
    let s3_router = build_live_s3_router(&svc);
    let s3_addr = args.s3_listen;
    tokio::spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::bind(s3_addr).await {
            info!("S3 offload gateway listening on http://{s3_addr}");
            let _ = axum::serve(listener, s3_router).await;
        }
    });
    if s3_addr.ip().is_loopback() {
        let sdn_s3_router = build_live_s3_router(&svc);
        let sdn_s3_addr = SocketAddr::from(([10, 88, 0, 1], s3_addr.port()));
        tokio::spawn(async move {
            // Retry briefly if nxbr0 bridge is brought up asynchronously during boot
            for _ in 0..6 {
                if let Ok(listener) = tokio::net::TcpListener::bind(sdn_s3_addr).await {
                    info!("S3 offload gateway listening on SDN http://{sdn_s3_addr} (s3.offload.klyro)");
                    let _ = axum::serve(listener, sdn_s3_router).await;
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        });
    }

    // 3. Live Media HLS Origin & Transcode Plan Server
    let media_router = build_live_media_router(&svc);
    let media_addr = args.media_listen;
    tokio::spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::bind(media_addr).await {
            info!("Media offload origin listening on http://{media_addr}");
            let _ = axum::serve(listener, media_router).await;
        }
    });

    // 4. Embedded Split-DNS Responder (*.offload.klyro + workloads) + per-bridge dnsmasq on nxbr0:53
    let dns_zone = svc.dns_zone.clone();
    let dns_addr = args.dns_listen;
    tokio::spawn(async move {
        match SplitDnsServer::bind(dns_addr, dns_zone).await {
            Ok(server) => {
                info!("Split-DNS listening on udp://{dns_addr}");
                server.run().await;
            }
            Err(e) => warn!("failed to bind split-DNS on {dns_addr}: {e}"),
        }
    });

    let svc_for_dns = svc.clone();
    tokio::spawn(async move {
        let st = svc_for_dns.sync_dnsmasq().await;
        if st.running {
            info!(
                "SDN dnsmasq resolver active on {}:{} (bridge {}, domain .{})",
                st.listen_ip, st.port, st.bridge, st.domain
            );
        } else if let Some(err) = st.last_error {
            warn!("SDN dnsmasq not started: {err}");
        }
        if !svc_for_dns.routes.list().is_empty()
            && let Err(e) = svc_for_dns.routes.apply_to_caddy().await
        {
            warn!("failed to sync published Caddy routes on startup: {e}");
        }
    });

    let scheme = if cfg.insecure { "http" } else { "https (mTLS)" };
    info!(
        "klyrod node {} serving gRPC on {scheme}://{}",
        cfg.node_id, cfg.grpc_listen
    );

    let svc_for_shutdown = svc.clone();
    klyro_daemon::system::spawn_watchdog_task();
    klyro_daemon::system::notify_ready();
    grpc_server_builder(pki.as_ref())?
        .add_service(control_server(svc))
        .add_service(raft_rpc_svc)
        .serve_with_shutdown(cfg.grpc_listen, async move {
            wait_for_shutdown_signal().await;
            klyro_daemon::system::notify_stopping();
            info!("shutting down klyrod");
            stop_dnsmasq_pid(&svc_for_shutdown.dnsmasq.pid_path());
        })
        .await?;

    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    let _ = s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn stop_dnsmasq_pid(pid_path: &std::path::Path) {
    // When dnsmasq is supervised by its own systemd unit, let systemd manage its lifecycle.
    let managed_by_unit = std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", "klyro-dnsmasq.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if managed_by_unit {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(pid_path) else {
        return;
    };
    let Ok(pid) = raw.trim().parse::<i32>() else {
        return;
    };
    if pid > 1 {
        #[cfg(unix)]
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        info!(pid, "sent SIGTERM to SDN dnsmasq child");
    }
}
