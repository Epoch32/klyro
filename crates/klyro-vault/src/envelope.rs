use crate::VaultError;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::RwLock;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Atomically writes sensitive bytes with mode `0600` from creation so secrets are never world-readable.
pub(crate) fn write_secret_file_0600(path: &Path, data: &[u8]) -> Result<(), VaultError> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = parent {
        fs::create_dir_all(dir)?;
    }

    let mut suffix = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut suffix);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("secret");
    let tmp_name = format!(
        ".{fname}.tmp.{}.{}",
        std::process::id(),
        klyro_core::util::hex_encode(&suffix)
    );
    let tmp_path = match parent {
        Some(dir) => dir.join(tmp_name),
        None => Path::new(&tmp_name).to_path_buf(),
    };

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = opts.open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.into());
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    Ok(())
}

/// Generates a random 32-byte ephemeral subkey (e.g. for HTTP sessions while Vault starts sealed).
pub fn generate_ephemeral_subkey() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn decode_b64(encoded: &str) -> Result<Self, VaultError> {
        let decoded = Zeroizing::new(
            B64.decode(encoded.trim())
                .map_err(|e| VaultError::Crypto(format!("invalid master key encoding: {e}")))?,
        );
        let bytes: [u8; 32] = decoded
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::Crypto("master key must be exactly 32 bytes".into()))?;
        Ok(Self(bytes))
    }

    pub fn encode_b64(&self) -> Zeroizing<String> {
        Zeroizing::new(B64.encode(self.0))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), VaultError> {
        let mut payload = Zeroizing::new(String::with_capacity(48));
        payload.push_str(&self.encode_b64());
        payload.push('\n');
        write_secret_file_0600(path, payload.as_bytes())
    }

    pub fn key_id(&self) -> String {
        let digest = Sha256::digest(self.0);
        format!("kek-{}", klyro_core::util::hex_encode(&digest[..8]))
    }

    /// Derives a domain-separated 32-byte subkey without exposing raw master key bytes.
    pub fn derive_subkey(&self, domain: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(domain);
        hasher.update(b":");
        hasher.update(self.0);
        hasher.finalize().into()
    }

    /// Loads an existing base64-encoded master key from disk or generates one atomically with `0600` perms.
    pub fn load_or_create(path: &Path) -> Result<Self, VaultError> {
        match fs::read_to_string(path) {
            Ok(encoded) => {
                let encoded = Zeroizing::new(encoded);
                return Self::decode_b64(&encoded);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        let key = Self::generate();
        key.save_to(path)?;
        Ok(key)
    }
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
/// Supports runtime sealing/unsealing for Sealed Boot mode; dropping the `MasterKey` zeroizes it.
pub struct Vault {
    master: RwLock<Option<MasterKey>>,
}

impl Vault {
    pub fn new(master: MasterKey) -> Self {
        Self {
            master: RwLock::new(Some(master)),
        }
    }

    pub fn sealed() -> Self {
        Self {
            master: RwLock::new(None),
        }
    }

    pub fn is_sealed(&self) -> bool {
        self.master
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_none()
    }

    pub fn key_id(&self) -> Option<String> {
        self.master
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(MasterKey::key_id)
    }

    pub fn unseal_with_master_key(&self, master: MasterKey) {
        let mut guard = self.master.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(master);
    }

    pub fn seal_vault(&self) {
        let mut guard = self.master.write().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    pub fn with_master_key<F, T>(&self, f: F) -> Result<T, VaultError>
    where
        F: FnOnce(&MasterKey) -> Result<T, VaultError>,
    {
        let guard = self.master.read().unwrap_or_else(|e| e.into_inner());
        let master = guard.as_ref().ok_or(VaultError::Sealed)?;
        f(master)
    }

    pub fn derive_subkey(&self, domain: &[u8]) -> Result<[u8; 32], VaultError> {
        self.with_master_key(|m| Ok(m.derive_subkey(domain)))
    }

    pub fn seal(&self, aad: &str, plaintext: &[u8]) -> Result<SealedSecret, VaultError> {
        let guard = self.master.read().unwrap_or_else(|e| e.into_inner());
        let master = guard.as_ref().ok_or(VaultError::Sealed)?;

        let mut dek = [0u8; 32];
        let mut dek_nonce = [0u8; 12];
        let mut data_nonce = [0u8; 12];
        let mut rng = rand::rngs::OsRng;
        rng.fill_bytes(&mut dek);
        rng.fill_bytes(&mut dek_nonce);
        rng.fill_bytes(&mut data_nonce);

        let kek_cipher = Aes256Gcm::new((&master.0).into());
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
            key_id: master.key_id(),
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
        let guard = self.master.read().unwrap_or_else(|e| e.into_inner());
        let master = guard.as_ref().ok_or(VaultError::Sealed)?;

        let kek_cipher = Aes256Gcm::new((&master.0).into());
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
