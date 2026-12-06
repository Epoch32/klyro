use crate::TunnelError;
use crate::framing::{StreamHeader, read_header, write_header};
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tokio::net::TcpStream;
use tracing::{debug, info, warn};

#[derive(Debug, Clone)]
pub struct PeerInfo {
    pub tunnel_id: String,
    pub region: String,
    pub capabilities: Vec<String>,
    pub last_heartbeat: Instant,
    pub cpu_pct: f32,
    pub gpu_pct: f32,
    pub active_tasks: u32,
}

#[derive(Clone)]
struct RegisteredPeer {
    info: PeerInfo,
    conn: Connection,
}

/// Registry of active mTLS QUIC tunnel peers, supporting reverse stream opening.
#[derive(Clone, Default)]
pub struct TunnelRegistry {
    peers: Arc<RwLock<BTreeMap<String, RegisteredPeer>>>,
}

impl TunnelRegistry {
    pub fn register(&self, info: PeerInfo, conn: Connection) {
        self.peers
            .write()
            .expect("tunnel registry lock")
            .insert(info.tunnel_id.clone(), RegisteredPeer { info, conn });
    }

    pub fn update_heartbeat(&self, tunnel_id: &str, cpu_pct: f32, gpu_pct: f32, active_tasks: u32) {
        if let Some(peer) = self
            .peers
            .write()
            .expect("tunnel registry lock")
            .get_mut(tunnel_id)
        {
            peer.info.last_heartbeat = Instant::now();
            peer.info.cpu_pct = cpu_pct;
            peer.info.gpu_pct = gpu_pct;
            peer.info.active_tasks = active_tasks;
        }
    }

    pub fn remove(&self, tunnel_id: &str) {
        self.peers
            .write()
            .expect("tunnel registry lock")
            .remove(tunnel_id);
    }

    pub fn list_peers(&self) -> Vec<PeerInfo> {
        self.peers
            .read()
            .expect("tunnel registry lock")
            .values()
            .map(|p| p.info.clone())
            .collect()
    }

    pub fn connection(&self, tunnel_id: &str) -> Option<Connection> {
        self.peers
            .read()
            .expect("tunnel registry lock")
            .get(tunnel_id)
            .map(|p| p.conn.clone())
    }

    /// Opens a reverse-proxied bidirectional QUIC stream down to `tunnel_id` targeting `target_addr`.
    pub async fn open_proxy_stream(
        &self,
        tunnel_id: &str,
        target_addr: impl Into<String>,
    ) -> Result<(SendStream, RecvStream), TunnelError> {
        let conn = self
            .connection(tunnel_id)
            .ok_or_else(|| TunnelError::PeerNotConnected(tunnel_id.to_string()))?;
        let (mut send, recv) = conn.open_bi().await?;
        write_header(
            &mut send,
            &StreamHeader::ProxyTcp {
                target_addr: target_addr.into(),
            },
        )
        .await?;
        Ok((send, recv))
    }
}

/// QUIC mTLS listener accepting persistent tunnels from `klyrod` or `klyro-worker` peers.
pub struct TunnelServer {
    endpoint: Endpoint,
    registry: TunnelRegistry,
}

impl TunnelServer {
    pub fn bind(addr: SocketAddr, server_cfg: quinn::ServerConfig) -> Result<Self, TunnelError> {
        let endpoint = Endpoint::server(server_cfg, addr)?;
        Ok(Self {
            endpoint,
            registry: TunnelRegistry::default(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TunnelError> {
        Ok(self.endpoint.local_addr()?)
    }

    pub fn registry(&self) -> TunnelRegistry {
        self.registry.clone()
    }

    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"shutdown");
    }

    pub async fn run(&self) {
        while let Some(incoming) = self.endpoint.accept().await {
            let registry = self.registry.clone();
            tokio::spawn(async move {
                match incoming.await {
                    Ok(conn) => handle_peer_connection(conn, registry).await,
                    Err(e) => warn!("QUIC handshake failed: {e}"),
                }
            });
        }
    }
}

async fn handle_peer_connection(conn: Connection, registry: TunnelRegistry) {
    let remote = conn.remote_address();
    let mut registered_id: Option<String> = None;

    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
        match read_header(&mut recv).await {
            Ok(StreamHeader::Register {
                tunnel_id,
                region,
                capabilities,
                ..
            }) => {
                info!("tunnel peer '{tunnel_id}' registered from {remote} ({region})");
                registered_id = Some(tunnel_id.clone());
                registry.register(
                    PeerInfo {
                        tunnel_id,
                        region,
                        capabilities,
                        last_heartbeat: Instant::now(),
                        cpu_pct: 0.0,
                        gpu_pct: 0.0,
                        active_tasks: 0,
                    },
                    conn.clone(),
                );
                let _ = write_header(
                    &mut send,
                    &StreamHeader::RegisterAck {
                        accepted: true,
                        heartbeat_interval_secs: 10,
                    },
                )
                .await;
                let _ = send.finish();
            }
            Ok(StreamHeader::Heartbeat {
                tunnel_id,
                cpu_pct,
                gpu_pct,
                active_tasks,
            }) => {
                registry.update_heartbeat(&tunnel_id, cpu_pct, gpu_pct, active_tasks);
                let _ = write_header(
                    &mut send,
                    &StreamHeader::HeartbeatAck {
                        keep_alive: true,
                        drain: false,
                    },
                )
                .await;
                let _ = send.finish();
            }
            Ok(StreamHeader::Echo) => {
                tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut recv, &mut send).await;
                    let _ = send.finish();
                });
            }
            Ok(StreamHeader::ProxyTcp { target_addr }) => {
                tokio::spawn(async move {
                    if let Err(e) = bridge_tcp_stream(&target_addr, send, recv).await {
                        debug!("proxy stream to {target_addr} ended: {e}");
                    }
                });
            }
            Ok(other) => warn!("unexpected stream header from {remote}: {other:?}"),
            Err(e) => {
                debug!("failed reading stream header from {remote}: {e}");
                break;
            }
        }
    }

    if let Some(id) = registered_id {
        info!("tunnel peer '{id}' disconnected");
        registry.remove(&id);
    }
}

/// Outbound mTLS QUIC client dialing a remote server and serving incoming reverse-proxy streams.
pub struct TunnelClient {
    endpoint: Endpoint,
    conn: Connection,
    tunnel_id: String,
}

impl TunnelClient {
    pub async fn connect(
        remote_addr: SocketAddr,
        server_name: &str,
        client_cfg: quinn::ClientConfig,
        tunnel_id: impl Into<String>,
        region: impl Into<String>,
        capabilities: Vec<String>,
        deadman_timeout_secs: u32,
    ) -> Result<Self, TunnelError> {
        let mut endpoint = Endpoint::client("0.0.0.0:0".parse().expect("valid bind addr"))?;
        endpoint.set_default_client_config(client_cfg);

        let conn = endpoint.connect(remote_addr, server_name)?.await?;
        let tunnel_id = tunnel_id.into();

        let (mut send, mut recv) = conn.open_bi().await?;
        write_header(
            &mut send,
            &StreamHeader::Register {
                tunnel_id: tunnel_id.clone(),
                region: region.into(),
                capabilities,
                deadman_timeout_secs,
            },
        )
        .await?;
        let _ = send.finish();

        match read_header(&mut recv).await? {
            StreamHeader::RegisterAck { accepted: true, .. } => {}
            other => {
                return Err(TunnelError::Protocol(format!(
                    "registration rejected: {other:?}"
                )));
            }
        }

        Ok(Self {
            endpoint,
            conn,
            tunnel_id,
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub async fn send_heartbeat(
        &self,
        cpu_pct: f32,
        gpu_pct: f32,
        active_tasks: u32,
    ) -> Result<bool, TunnelError> {
        let (mut send, mut recv) = self.conn.open_bi().await?;
        write_header(
            &mut send,
            &StreamHeader::Heartbeat {
                tunnel_id: self.tunnel_id.clone(),
                cpu_pct,
                gpu_pct,
                active_tasks,
            },
        )
        .await?;
        let _ = send.finish();
        match read_header(&mut recv).await? {
            StreamHeader::HeartbeatAck { keep_alive, .. } => Ok(keep_alive),
            other => Err(TunnelError::Protocol(format!(
                "unexpected heartbeat ack: {other:?}"
            ))),
        }
    }

    /// Serves incoming reverse streams opened by the remote peer (e.g., Edge HTTP -> local SDN).
    pub async fn serve_incoming(&self) {
        while let Ok((mut send, mut recv)) = self.conn.accept_bi().await {
            tokio::spawn(async move {
                match read_header(&mut recv).await {
                    Ok(StreamHeader::ProxyTcp { target_addr }) => {
                        if let Err(e) = bridge_tcp_stream(&target_addr, send, recv).await {
                            debug!("reverse proxy to {target_addr} closed: {e}");
                        }
                    }
                    Ok(StreamHeader::Echo) => {
                        let _ = tokio::io::copy(&mut recv, &mut send).await;
                        let _ = send.finish();
                    }
                    Ok(other) => warn!("unexpected reverse stream header: {other:?}"),
                    Err(e) => debug!("reverse stream header error: {e}"),
                }
            });
        }
    }

    pub fn close(&self) {
        self.conn.close(0u32.into(), b"client shutdown");
        self.endpoint.close(0u32.into(), b"client shutdown");
    }
}

async fn bridge_tcp_stream(
    target_addr: &str,
    mut quic_send: SendStream,
    mut quic_recv: RecvStream,
) -> Result<(), TunnelError> {
    let tcp = TcpStream::connect(target_addr).await?;
    let (mut tcp_read, mut tcp_write) = tcp.into_split();

    let c2s = tokio::io::copy(&mut quic_recv, &mut tcp_write);
    let s2c = tokio::io::copy(&mut tcp_read, &mut quic_send);
    let _ = tokio::try_join!(c2s, s2c)?;
    let _ = quic_send.finish();
    Ok(())
}
