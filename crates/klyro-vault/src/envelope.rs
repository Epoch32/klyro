use crate::VaultError;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn key_id(&self) -> String {
        let digest = Sha256::digest(self.0);
        format!("kek-{}", hex_prefix(&digest[..8]))
    }

    /// Derives a domain-separated 32-byte subkey without exposing raw master key bytes.
    pub fn derive_subkey(&self, domain: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(domain);
        hasher.update(b":");
        hasher.update(self.0);
        hasher.finalize().into()
    }

    /// Loads an existing base64-encoded master key from disk or generates one with `0600` perms.
    pub fn load_or_create(path: &Path) -> Result<Self, VaultError> {
        match fs::read_to_string(path) {
            Ok(encoded) => {
                let decoded = B64
                    .decode(encoded.trim())
                    .map_err(|e| VaultError::Crypto(format!("invalid master key encoding: {e}")))?;
                let bytes: [u8; 32] = decoded
                    .try_into()
                    .map_err(|_| VaultError::Crypto("master key must be exactly 32 bytes".into()))?;
                return Ok(Self(bytes));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let key = Self::generate();
        let encoded = B64.encode(key.0);
        fs::write(path, format!("{encoded}\n"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(key)
    }
}

fn hex_prefix(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Symmetric AEAD suite tagged on every [`SealedSecret`] for crypto-agility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CipherSuite {
    #[default]
    Aes256Gcm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedSecret {
    pub version: u8,
    pub cipher: CipherSuite,
    pub key_id: String,
    pub dek_nonce: [u8; 12],
    pub wrapped_dek: Vec<u8>,
    pub data_nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

/// Performs AES-256-GCM envelope encryption using per-secret random DEKs bound to an AAD context.
pub struct Vault {
    master: MasterKey,
}

impl Vault {
    pub fn new(master: MasterKey) -> Self {
        Self { master }
    }

    pub fn key_id(&self) -> String {
        self.master.key_id()
    }

    pub fn seal(&self, aad: &str, plaintext: &[u8]) -> Result<SealedSecret, VaultError> {
        let mut dek = [0u8; 32];
        let mut dek_nonce = [0u8; 12];
        let mut data_nonce = [0u8; 12];
        let mut rng = rand::thread_rng();
        rng.fill_bytes(&mut dek);
        rng.fill_bytes(&mut dek_nonce);
        rng.fill_bytes(&mut data_nonce);

        let kek_cipher = Aes256Gcm::new((&self.master.0).into());
        let wrapped_dek = kek_cipher
            .encrypt(
                Nonce::from_slice(&dek_nonce),
                Payload {
                    msg: &dek,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::Crypto("failed to wrap DEK".into()))?;

        let data_cipher =
            Aes256Gcm::new_from_slice(&dek).map_err(|e| VaultError::Crypto(e.to_string()))?;
        dek.zeroize();

        let ciphertext = data_cipher
            .encrypt(
                Nonce::from_slice(&data_nonce),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::Crypto("failed to encrypt payload".into()))?;

        Ok(SealedSecret {
            version: 1,
            cipher: CipherSuite::Aes256Gcm,
            key_id: self.master.key_id(),
            dek_nonce,
            wrapped_dek,
            data_nonce,
            ciphertext,
        })
    }

    pub fn unseal(&self, aad: &str, sealed: &SealedSecret) -> Result<Vec<u8>, VaultError> {
        if sealed.version != 1 {
            return Err(VaultError::Crypto(format!(
                "unsupported sealed secret version {}",
                sealed.version
            )));
        }
        let kek_cipher = Aes256Gcm::new((&self.master.0).into());
        let mut dek = kek_cipher
            .decrypt(
                Nonce::from_slice(&sealed.dek_nonce),
                Payload {
                    msg: &sealed.wrapped_dek,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::AuthFailed)?;

        let data_cipher =
            Aes256Gcm::new_from_slice(&dek).map_err(|e| VaultError::Crypto(e.to_string()))?;
        dek.zeroize();

        data_cipher
            .decrypt(
                Nonce::from_slice(&sealed.data_nonce),
                Payload {
                    msg: &sealed.ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::AuthFailed)
    }
}
