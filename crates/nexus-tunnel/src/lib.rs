pub mod endpoint;
pub mod framing;
pub mod tls;

pub use endpoint::{PeerInfo, TunnelClient, TunnelRegistry, TunnelServer};
pub use framing::StreamHeader;
pub use tls::{ALPN_NEXUS_TUNNEL, build_client_config, build_server_config};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum TunnelError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("TLS error: {0}")]
    Tls(String),

    #[error("QUIC connect error: {0}")]
    Connect(#[from] quinn::ConnectError),

    #[error("QUIC connection error: {0}")]
    Connection(#[from] quinn::ConnectionError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("tunnel peer '{0}' is not connected")]
    PeerNotConnected(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_vault::ClusterCa;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn mtls_quic_outbound_reverse_tunnel_proxies_local_tcp_service() {
        // 1. Provision mTLS certs via Nexus Cluster CA
        let ca = ClusterCa::generate("nexus-tunnel-test").unwrap();
        let srv_cert = ca
            .issue_server_cert("edge-vps", vec!["localhost".into(), "127.0.0.1".into()])
            .unwrap();
        let cli_cert = ca.issue_client_cert("home-nexusd").unwrap();

        let srv_cfg =
            build_server_config(&ca.cert_pem(), &srv_cert.cert_pem, &srv_cert.key_pem).unwrap();
        let cli_cfg =
            build_client_config(&ca.cert_pem(), &cli_cert.cert_pem, &cli_cert.key_pem).unwrap();

        // 2. Start a mock local service behind "home NAT"
        let mock_app = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_app_addr = mock_app.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = mock_app.accept().await {
                let mut buf = [0u8; 64];
                let n = sock.read(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], b"GET /ping HTTP/1.1\r\n\r\n");
                sock.write_all(b"HTTP/1.1 200 OK\r\n\r\npong-from-home")
                    .await
                    .unwrap();
            }
        });

        // 3. Start remote Edge QUIC server
        let server = std::sync::Arc::new(
            TunnelServer::bind("127.0.0.1:0".parse().unwrap(), srv_cfg).unwrap(),
        );
        let edge_addr = server.local_addr().unwrap();
        let registry = server.registry();
        let srv_runner = server.clone();
        tokio::spawn(async move { srv_runner.run().await });

        // 4. Home node connects OUTBOUND to remote Edge VPS over mTLS QUIC
        let client = std::sync::Arc::new(
            TunnelClient::connect(
                edge_addr,
                "localhost",
                cli_cfg,
                "home-node-1",
                "us-central",
                vec!["http_edge".into()],
                600,
            )
            .await
            .unwrap(),
        );
        let cli_runner = client.clone();
        tokio::spawn(async move { cli_runner.serve_incoming().await });

        // Verify heartbeat updates peer telemetry
        assert!(client.send_heartbeat(12.5, 45.0, 2).await.unwrap());
        let peers = registry.list_peers();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].tunnel_id, "home-node-1");

        // 5. Remote Edge VPS opens reverse proxy stream back through the outbound tunnel!
        let (mut send, mut recv) = registry
            .open_proxy_stream("home-node-1", mock_app_addr.to_string())
            .await
            .unwrap();
        send.write_all(b"GET /ping HTTP/1.1\r\n\r\n").await.unwrap();
        send.finish().unwrap();

        let response = recv.read_to_end(4096).await.unwrap();
        assert_eq!(response, b"HTTP/1.1 200 OK\r\n\r\npong-from-home");

        client.close();
        server.close();
    }
}
