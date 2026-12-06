use crate::VaultError;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct IssuedCert {
    pub cert_pem: String,
    pub key_pem: String,
}

impl IssuedCert {
    pub fn write_to(&self, cert_path: &Path, key_path: &Path) -> Result<(), VaultError> {
        if let Some(parent) = cert_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(cert_path, &self.cert_pem)?;
        fs::write(key_path, &self.key_pem)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(key_path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

/// Embedded Cluster Root CA issuing short-lived mTLS certs for nodes, `klyro-worker`, and `klyroctl`.
pub struct ClusterCa {
    cert: Certificate,
    key: KeyPair,
}

impl ClusterCa {
    pub fn generate(cluster_name: &str) -> Result<Self, VaultError> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(DnType::CommonName, format!("{cluster_name} Root CA"));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let cert = params.self_signed(&key)?;
        Ok(Self { cert, key })
    }

    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, VaultError> {
        let key = KeyPair::from_pem(key_pem)?;
        let params = CertificateParams::from_ca_cert_pem(cert_pem)?;
        let cert = params.self_signed(&key)?;
        Ok(Self { cert, key })
    }

    pub fn load_or_create(pki_dir: &Path, cluster_name: &str) -> Result<Self, VaultError> {
        let ca_cert_path = pki_dir.join("ca.crt");
        let ca_key_path = pki_dir.join("ca.key");
        if ca_cert_path.exists() && ca_key_path.exists() {
            let cert_pem = fs::read_to_string(&ca_cert_path)?;
            let key_pem = fs::read_to_string(&ca_key_path)?;
            return Self::from_pem(&cert_pem, &key_pem);
        }

        fs::create_dir_all(pki_dir)?;
        let ca = Self::generate(cluster_name)?;
        IssuedCert {
            cert_pem: ca.cert_pem(),
            key_pem: ca.key_pem(),
        }
        .write_to(&ca_cert_path, &ca_key_path)?;
        Ok(ca)
    }

    pub fn cert_pem(&self) -> String {
        self.cert.pem()
    }

    pub fn key_pem(&self) -> String {
        self.key.serialize_pem()
    }

    pub fn issue_server_cert(
        &self,
        common_name: &str,
        sans: Vec<String>,
    ) -> Result<IssuedCert, VaultError> {
        let leaf_key = KeyPair::generate()?;
        let mut params = CertificateParams::new(sans)?;
        params
            .distinguished_name
            .push(DnType::CommonName, common_name);
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ServerAuth,
            ExtendedKeyUsagePurpose::ClientAuth,
        ];
        let cert = params.signed_by(&leaf_key, &self.cert, &self.key)?;
        Ok(IssuedCert {
            cert_pem: cert.pem(),
            key_pem: leaf_key.serialize_pem(),
        })
    }

    pub fn issue_client_cert(&self, subject: &str) -> Result<IssuedCert, VaultError> {
        let leaf_key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, subject);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = params.signed_by(&leaf_key, &self.cert, &self.key)?;
        Ok(IssuedCert {
            cert_pem: cert.pem(),
            key_pem: leaf_key.serialize_pem(),
        })
    }
}
