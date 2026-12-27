use anyhow::Context;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert, ResolvesServerCertUsingSni};
use rustls::sign::CertifiedKey;
use std::fs::File;
use std::io::BufReader;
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
        let certs = parse_pem_certs(cert_pem);
        if certs.is_empty() {
            anyhow::bail!("no certificates found in fallback PEM");
        }
        let key = parse_private_key_pem(key_pem)?;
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
    let certs = rustls_pemfile_certs(&mut cert_reader)?;
    if certs.is_empty() {
        anyhow::bail!("no certificates found in {}", cert_path.display());
    }
    let key = load_private_key(key_path)?;
    let signing_key = rustls::crypto::aws_lc_rs::sign::any_supported_type(&key)
        .map_err(|e| anyhow::anyhow!("unsupported private key: {e}"))?;
    Ok(CertifiedKey::new(certs, signing_key))
}

fn rustls_pemfile_certs(reader: &mut BufReader<File>) -> anyhow::Result<Vec<CertificateDer<'static>>> {
    use std::io::Read;
    let mut pem = String::new();
    reader.read_to_string(&mut pem)?;
    Ok(parse_pem_certs(&pem))
}

fn parse_pem_certs(pem: &str) -> Vec<CertificateDer<'static>> {
    let mut out = Vec::new();
    let mut rest = pem;
    while let Some(start) = rest.find("-----BEGIN CERTIFICATE-----") {
        let after_start = &rest[start..];
        let Some(end) = after_start.find("-----END CERTIFICATE-----") else {
            break;
        };
        let block = &after_start[..end + "-----END CERTIFICATE-----".len()];
        let body: String = block
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        if let Ok(der) = base64_decode(&body) {
            out.push(CertificateDer::from(der));
        }
        rest = &after_start[end + "-----END CERTIFICATE-----".len()..];
    }
    out
}

fn load_private_key(key_path: &Path) -> anyhow::Result<PrivateKeyDer<'static>> {
    let pem = std::fs::read_to_string(key_path)?;
    parse_private_key_pem(&pem).with_context(|| format!("in {}", key_path.display()))
}

fn parse_private_key_pem(pem: &str) -> anyhow::Result<PrivateKeyDer<'static>> {
    for (begin, end, kind) in [
        ("-----BEGIN PRIVATE KEY-----", "-----END PRIVATE KEY-----", "pkcs8"),
        ("-----BEGIN EC PRIVATE KEY-----", "-----END EC PRIVATE KEY-----", "sec1"),
        ("-----BEGIN RSA PRIVATE KEY-----", "-----END RSA PRIVATE KEY-----", "pkcs1"),
    ] {
        if let Some(s) = pem.find(begin)
            && let Some(e) = pem[s..].find(end)
        {
            let body: String = pem[s..s + e]
                .lines()
                .filter(|l| !l.starts_with("-----"))
                .collect();
            let der = base64_decode(&body)?;
            return Ok(match kind {
                "pkcs8" => PrivateKeyDer::Pkcs8(der.into()),
                "sec1" => PrivateKeyDer::Sec1(der.into()),
                _ => PrivateKeyDer::Pkcs1(der.into()),
            });
        }
    }
    anyhow::bail!("no supported private key found in PEM")
}

fn base64_decode(input: &str) -> anyhow::Result<Vec<u8>> {
    const TABLE: &[i8; 256] = &{
        let mut t = [-1i8; 256];
        let alpha = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut i = 0;
        while i < 64 {
            t[alpha[i] as usize] = i as i8;
            i += 1;
        }
        t
    };
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = TABLE[b as usize];
        if val < 0 {
            anyhow::bail!("invalid base64 byte");
        }
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}
