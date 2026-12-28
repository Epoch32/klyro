use anyhow::Context;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert, ResolvesServerCertUsingSni};
use rustls::sign::CertifiedKey;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;
use std::sync::{Arc, RwLock};

#[derive(Debug)]
pub struct DynamicSniResolver {
    inner: RwLock<Arc<ResolvesServerCertUsingSni>>,
    fallback: RwLock<Option<Arc<CertifiedKey>>>,
}

impl Default for DynamicSniResolver {
    fn default() -> Self {
        Self {
            inner: RwLock::new(Arc::new(ResolvesServerCertUsingSni::new())),
            fallback: RwLock::new(None),
        }
    }
}

impl DynamicSniResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_fallback_pem(&self, cert_pem: &str, key_pem: &str) -> anyhow::Result<()> {
        let certs: Vec<CertificateDer<'static>> =
            rustls_pemfile::certs(&mut Cursor::new(cert_pem.as_bytes()))
                .collect::<Result<Vec<_>, _>>()
                .context("failed parsing fallback certificate PEM")?;
        if certs.is_empty() {
            anyhow::bail!("no certificates found in fallback PEM");
        }
        let key: PrivateKeyDer<'static> =
            rustls_pemfile::private_key(&mut Cursor::new(key_pem.as_bytes()))
                .context("failed parsing fallback private key PEM")?
                .ok_or_else(|| anyhow::anyhow!("no supported private key found in fallback PEM"))?;
        let signing_key = rustls::crypto::aws_lc_rs::sign::any_supported_type(&key)
            .map_err(|e| anyhow::anyhow!("unsupported fallback private key: {e}"))?;
        *self.fallback.write().expect("sni fallback lock") =
            Some(Arc::new(CertifiedKey::new(certs, signing_key)));
        Ok(())
    }

    pub fn reload_from_pairs(&self, pairs: &[(&str, &Path, &Path)]) -> anyhow::Result<()> {
        let mut next = ResolvesServerCertUsingSni::new();
        for (host, cert_path, key_path) in pairs {
            if !cert_path.is_file() || !key_path.is_file() {
                continue;
            }
            let ck = load_certified_key(cert_path, key_path)
                .with_context(|| format!("failed loading cert for {host}"))?;
            next.add(host, ck)
                .map_err(|e| anyhow::anyhow!("invalid SNI cert for {host}: {e}"))?;
        }
        *self.inner.write().expect("sni lock") = Arc::new(next);
        Ok(())
    }
}

impl ResolvesServerCert for DynamicSniResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let guard = self.inner.read().expect("sni lock").clone();
        guard
            .resolve(client_hello)
            .or_else(|| self.fallback.read().expect("sni fallback lock").clone())
    }
}

fn load_certified_key(cert_path: &Path, key_path: &Path) -> anyhow::Result<CertifiedKey> {
    let mut cert_reader = BufReader::new(File::open(cert_path)?);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("in {}", cert_path.display()))?;
    if certs.is_empty() {
        anyhow::bail!("no certificates found in {}", cert_path.display());
    }
    let mut key_reader = BufReader::new(File::open(key_path)?);
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .with_context(|| format!("in {}", key_path.display()))?
        .ok_or_else(|| anyhow::anyhow!("no supported private key found in {}", key_path.display()))?;
    let signing_key = rustls::crypto::aws_lc_rs::sign::any_supported_type(&key)
        .map_err(|e| anyhow::anyhow!("unsupported private key: {e}"))?;
    Ok(CertifiedKey::new(certs, signing_key))
}
