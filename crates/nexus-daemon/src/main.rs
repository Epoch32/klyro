use anyhow::Result;
use clap::Parser;
use nexus_daemon::{
    DaemonConfig, build_http_router, control_server, grpc_server_builder, init_control_service,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use tracing::info;

#[derive(Debug, Parser)]
#[command(name = "nexusd", version, about = "Nexus control-plane daemon")]
struct Args {
    #[arg(long, default_value_t = 1)]
    node_id: u64,

    #[arg(long, default_value = ".nexus/data")]
    data_dir: PathBuf,

    #[arg(long, default_value = "127.0.0.1:50051")]
    grpc_listen: SocketAddr,

    #[arg(long, default_value = "127.0.0.1:8080")]
    http_listen: SocketAddr,

    /// Disable mTLS on the gRPC listener (development only).
    #[arg(long)]
    insecure: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nexusd=info,nexus_daemon=info".into()),
        )
        .init();

    let args = Args::parse();
    let cfg = DaemonConfig {
        node_id: args.node_id,
        data_dir: args.data_dir,
        grpc_listen: args.grpc_listen,
        http_listen: Some(args.http_listen),
        insecure: args.insecure,
    };

    let (svc, pki) = init_control_service(&cfg).await?;
    let http_router = build_http_router(svc.clone());
    let http_addr = args.http_listen;
    tokio::spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::bind(http_addr).await {
            info!("HTTP API listening on http://{http_addr}");
            let _ = axum::serve(listener, http_router).await;
        }
    });

    let scheme = if cfg.insecure { "http" } else { "https (mTLS)" };
    info!("nexusd node {} serving gRPC on {scheme}://{}", cfg.node_id, cfg.grpc_listen);

    grpc_server_builder(pki.as_ref())?
        .add_service(control_server(svc))
        .serve_with_shutdown(cfg.grpc_listen, async {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutting down nexusd");
        })
        .await?;

    Ok(())
}
