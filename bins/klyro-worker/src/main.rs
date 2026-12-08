use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use klyro_core::manifest::WafProfile;
use klyro_engine_edge::{EdgeConfig, EdgeProxyState, EdgeUpstreamRule, build_edge_router};
use klyro_telemetry::TelemetryHandle;
use klyro_tunnel::{TunnelClient, TunnelServer, build_client_config, build_server_config};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

#[derive(Debug, Parser)]
#[command(name = "klyro-worker", version, about = "Standalone Klyro remote worker agent")]
struct Cli {
    /// Directory containing ca.crt and either server.{crt,key} or client.{crt,key}.
    #[arg(long, global = true, default_value = ".klyro/data/pki")]
    pki_dir: PathBuf,

    #[command(subcommand)]
    mode: Mode,
}

#[derive(Debug, Subcommand)]
enum Mode {
    /// Run as an Edge QUIC tunnel endpoint + HTTP Edge reverse proxy for home `klyrod` nodes.
    Edge {
        #[arg(long, default_value = "0.0.0.0:7443")]
        listen: SocketAddr,
        #[arg(long, default_value = "0.0.0.0:8088")]
        http_listen: SocketAddr,
        /// Upstream rule(s) in `domain=tunnel_id@host:port` format (e.g. `app.example.com=home-node-1@127.0.0.1:8096`).
        #[arg(long = "upstream")]
        upstreams: Vec<String>,
        #[arg(long = "cache-path", default_values_t = vec!["/hls/*".to_string(), "/static/*".to_string()])]
        cache_paths: Vec<String>,
    },
    /// Run as a remote compute/media worker connecting to `klyrod` with heartbeats and dead-man's switch.
    Agent {
        #[arg(long)]
        connect: SocketAddr,
        #[arg(long, default_value = "localhost")]
        server_name: String,
        #[arg(long)]
        tunnel_id: String,
        #[arg(long, default_value = "unknown")]
        region: String,
        #[arg(long, value_delimiter = ',', default_value = "http_edge")]
        capabilities: Vec<String>,
        /// Grace period before an ephemeral worker self-terminates on lost control-plane heartbeats.
        #[arg(long, default_value_t = 600)]
        deadman_timeout_secs: u32,
        /// Exit cleanly (triggering cloud instance shutdown) if dead-man's switch trips.
        #[arg(long)]
        ephemeral: bool,
    },
}

fn read_pem(dir: &Path, file: &str) -> Result<String> {
    let path = dir.join(file);
    std::fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "klyro_worker=info,klyro_tunnel=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let ca_pem = read_pem(&cli.pki_dir, "ca.crt")?;

    match cli.mode {
        Mode::Edge {
            listen,
            http_listen,
            upstreams,
            cache_paths,
        } => {
            let cert_pem = read_pem(&cli.pki_dir, "server.crt")?;
            let key_pem = read_pem(&cli.pki_dir, "server.key")?;
            let cfg = build_server_config(&ca_pem, &cert_pem, &key_pem)?;
            let server = Arc::new(TunnelServer::bind(listen, cfg)?);
            let registry = server.registry();
            info!("klyro-worker edge QUIC tunnel listening on quic://{listen} (mTLS)");

            let mut rules = Vec::new();
            for spec in upstreams {
                if let Some((domain, rhs)) = spec.split_once('=') {
                    if let Some((tunnel_id, target_addr)) = rhs.split_once('@') {
                        rules.push(EdgeUpstreamRule {
                            domain: domain.to_string(),
                            path_prefix: "/".into(),
                            tunnel_id: tunnel_id.to_string(),
                            target_addr: target_addr.to_string(),
                            preserve_host: true,
                        });
                    }
                }
            }

            let edge_router = build_edge_router(EdgeProxyState::new(
                EdgeConfig {
                    waf: WafProfile::Basic,
                    cache_paths,
                    cache_ttl: Duration::from_secs(60),
                    upstreams: rules,
                },
                registry,
            ));
            tokio::spawn(async move {
                if let Ok(listener) = tokio::net::TcpListener::bind(http_listen).await {
                    info!("klyro-worker HTTP Edge proxy listening on http://{http_listen}");
                    let _ = axum::serve(listener, edge_router).await;
                }
            });

            let runner = server.clone();
            tokio::select! {
                _ = runner.run() => {}
                _ = tokio::signal::ctrl_c() => {
                    info!("shutting down klyro-worker edge");
                    server.close();
                }
            }
        }
        Mode::Agent {
            connect,
            server_name,
            tunnel_id,
            region,
            capabilities,
            deadman_timeout_secs,
            ephemeral,
        } => {
            let cert_pem = read_pem(&cli.pki_dir, "client.crt")?;
            let key_pem = read_pem(&cli.pki_dir, "client.key")?;
            let cfg = build_client_config(&ca_pem, &cert_pem, &key_pem)?;
            let telemetry = TelemetryHandle::spawn(Duration::from_secs(2), "/");
            let deadman = Duration::from_secs(deadman_timeout_secs as u64);
            let mut last_healthy = Instant::now();

            loop {
                match TunnelClient::connect(
                    connect,
                    &server_name,
                    cfg.clone(),
                    &tunnel_id,
                    &region,
                    capabilities.clone(),
                    deadman_timeout_secs,
                )
                .await
                {
                    Ok(client) => {
                        info!("connected worker '{tunnel_id}' to {connect}");
                        last_healthy = Instant::now();
                        let client = Arc::new(client);

                        let incoming = {
                            let c = client.clone();
                            tokio::spawn(async move { c.serve_incoming().await })
                        };

                        let mut hb_tick = tokio::time::interval(Duration::from_secs(10));
                        loop {
                            tokio::select! {
                                _ = tokio::signal::ctrl_c() => {
                                    info!("shutting down worker '{tunnel_id}'");
                                    client.close();
                                    return Ok(());
                                }
                                _ = hb_tick.tick() => {
                                    let snap = telemetry.snapshot();
                                    match client.send_heartbeat(snap.local_cpu_util as f32, snap.local_gpu_util as f32, 0).await {
                                        Ok(true) => last_healthy = Instant::now(),
                                        Ok(false) => {
                                            warn!("control plane requested drain/stop for '{tunnel_id}'");
                                            client.close();
                                            return Ok(());
                                        }
                                        Err(e) => {
                                            warn!("heartbeat lost: {e}");
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        incoming.abort();
                        client.close();
                    }
                    Err(e) => {
                        warn!("failed to connect to {connect}: {e}");
                    }
                }

                if ephemeral && last_healthy.elapsed() >= deadman {
                    error!(
                        "dead-man's switch tripped after {}s without control-plane heartbeat; exiting",
                        deadman_timeout_secs
                    );
                    return Ok(());
                }

                tokio::select! {
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        }
    }

    Ok(())
}
