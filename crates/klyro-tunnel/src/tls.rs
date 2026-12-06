use crate::TunnelError;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

pub const ALPN_KLYRO_TUNNEL: &[u8] = b"klyro-tunnel/1";

fn parse_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, TunnelError> {
    let mut reader = Cursor::new(pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<_, _>>()
        .map_err(|e| TunnelError::Tls(format!("invalid certificate PEM: {e}")))?;
    if certs.is_empty() {
        return Err(TunnelError::Tls("no certificates found in PEM".into()));
    }
    Ok(certs)
}

fn parse_key(pem: &str) -> Result<PrivateKeyDer<'static>, TunnelError> {
    let mut reader = Cursor::new(pem.as_bytes());
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| TunnelError::Tls(format!("invalid private key PEM: {e}")))?
        .ok_or_else(|| TunnelError::Tls("no private key found in PEM".into()))
}

fn root_store(ca_pem: &str) -> Result<Arc<RootCertStore>, TunnelError> {
    let mut store = RootCertStore::empty();
    for cert in parse_certs(ca_pem)? {
        store
            .add(cert)
            .map_err(|e| TunnelError::Tls(format!("failed to add CA cert: {e}")))?;
    }
    Ok(Arc::new(store))
}

fn transport_config() -> Arc<quinn::TransportConfig> {
    let mut cfg = quinn::TransportConfig::default();
    cfg.keep_alive_interval(Some(Duration::from_secs(10)));
    cfg.max_idle_timeout(Some(
        Duration::from_secs(60)
            .try_into()
            .expect("valid idle timeout"),
    ));
    Arc::new(cfg)
}

/// Builds a strict mTLS `quinn::ServerConfig` verifying client certs against the Klyro Cluster CA.
pub fn build_server_config(
    ca_cert_pem: &str,
    server_cert_pem: &str,
    server_key_pem: &str,
) -> Result<quinn::ServerConfig, TunnelError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(root_store(ca_cert_pem)?, provider.clone())
        .build()
        .map_err(|e| TunnelError::Tls(format!("client verifier error: {e}")))?;

    let mut tls = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TunnelError::Tls(e.to_string()))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(parse_certs(server_cert_pem)?, parse_key(server_key_pem)?)
        .map_err(|e| TunnelError::Tls(e.to_string()))?;
    tls.alpn_protocols = vec![ALPN_KLYRO_TUNNEL.to_vec()];

    let quic_tls = QuicServerConfig::try_from(tls)
        .map_err(|e| TunnelError::Tls(format!("QUIC server TLS config: {e}")))?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(quic_tls));
    cfg.transport_config(transport_config());
    Ok(cfg)
}

/// Builds a strict mTLS `quinn::ClientConfig` presenting a client cert signed by the Klyro Cluster CA.
pub fn build_client_config(
    ca_cert_pem: &str,
    client_cert_pem: &str,
    client_key_pem: &str,
) -> Result<quinn::ClientConfig, TunnelError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TunnelError::Tls(e.to_string()))?
        .with_root_certificates(root_store(ca_cert_pem)?)
        .with_client_auth_cert(parse_certs(client_cert_pem)?, parse_key(client_key_pem)?)
        .map_err(|e| TunnelError::Tls(e.to_string()))?;
    tls.alpn_protocols = vec![ALPN_KLYRO_TUNNEL.to_vec()];

    let quic_tls = QuicClientConfig::try_from(tls)
        .map_err(|e| TunnelError::Tls(format!("QUIC client TLS config: {e}")))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(quic_tls));
    cfg.transport_config(transport_config());
    Ok(cfg)
}
