pub mod envelope;
pub mod keystore;
pub mod passphrase;
pub mod pki;
mod systemd_creds;

pub use envelope::{CipherSuite, MasterKey, SealedSecret, Vault, generate_ephemeral_subkey};
pub use keystore::{KeyBackend, KeystoreStatus, MasterKeyStore, SystemdCredsCaps};
pub use passphrase::{
    EncryptedBundle, RECOVERY_BUNDLE_MAGIC, SEALED_MASTER_KEY_MAGIC, ct_eq,
    decrypt_sealed_master_key, decrypt_with_passphrase, encrypt_sealed_master_key,
    encrypt_with_passphrase, hmac_sha256, pbkdf2_hmac_sha256, random_hex,
};
pub use pki::{ClusterCa, IssuedCert};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("cryptographic error: {0}")]
    Crypto(String),

    #[error("decryption failed: invalid key, corrupted ciphertext, or mismatched AAD")]
    AuthFailed,

    #[error("vault is sealed — unlock it in Settings or via `klyroctl vault unseal`")]
    Sealed,

    #[error("PKI error: {0}")]
    Pki(#[from] rcgen::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_roundtrip_and_tamper_detection() {
        let vault = Vault::new(MasterKey::generate());
        let sealed = vault.seal("providers/cloudflare_r2", b"super-secret-token").unwrap();

        assert_eq!(
            vault.unseal("providers/cloudflare_r2", &sealed).unwrap(),
            b"super-secret-token"
        );
        // Swapping AAD path must fail authentication
        assert!(vault.unseal("providers/other", &sealed).is_err());

        // Different master key must fail
        let other = Vault::new(MasterKey::generate());
        assert!(other.unseal("providers/cloudflare_r2", &sealed).is_err());

        // Corrupted ciphertext must fail
        let mut tampered = sealed.clone();
        tampered.ciphertext[0] ^= 0xff;
        assert!(vault.unseal("providers/cloudflare_r2", &tampered).is_err());
    }

    #[test]
    fn cluster_ca_issues_server_and_client_certs() {
        let ca = ClusterCa::generate("klyro-test").unwrap();
        let reloaded = ClusterCa::from_pem(&ca.cert_pem(), &ca.key_pem()).unwrap();

        let srv = reloaded
            .issue_server_cert("klyrod-node-1", vec!["localhost".into(), "127.0.0.1".into()])
            .unwrap();
        assert!(srv.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(srv.key_pem.contains("BEGIN PRIVATE KEY"));

        let cli = reloaded.issue_client_cert("klyroctl-admin").unwrap();
        assert!(cli.cert_pem.contains("BEGIN CERTIFICATE"));
    }
}
