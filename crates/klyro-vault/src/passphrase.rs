use crate::VaultError;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const RECOVERY_BUNDLE_MAGIC: &str = "KLYRO-RECOVERY-V1";
pub const SEALED_MASTER_KEY_MAGIC: &str = "KLYRO-SEALED-KEY-V1";
pub const DEFAULT_PBKDF2_ITERATIONS: u32 = 200_000;
const RECOVERY_AAD: &[u8] = b"klyro-recovery-bundle-v1";
const SEALED_MASTER_KEY_AAD: &[u8] = b"klyro-sealed-master-key-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedBundle {
    pub magic: String,
    pub kdf: String,
    pub iterations: u32,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// Precomputed RFC 2104 HMAC-SHA256 key states (`ipad` and `opad` hashed once).
struct HmacSha256Key {
    inner: Sha256,
    outer: Sha256,
}

impl HmacSha256Key {
    fn new(key: &[u8]) -> Self {
        let mut k_block = [0u8; 64];
        if key.len() > 64 {
            let h = Sha256::digest(key);
            k_block[..32].copy_from_slice(&h);
        } else {
            k_block[..key.len()].copy_from_slice(key);
        }
        let mut ipad = [0x36u8; 64];
        let mut opad = [0x5cu8; 64];
        for i in 0..64 {
            ipad[i] ^= k_block[i];
            opad[i] ^= k_block[i];
        }
        let mut inner = Sha256::new();
        inner.update(ipad);
        let mut outer = Sha256::new();
        outer.update(opad);
        Self { inner, outer }
    }

    fn compute(&self, data: &[u8]) -> [u8; 32] {
        let mut inner = self.inner.clone();
        inner.update(data);
        let inner_hash = inner.finalize();

        let mut outer = self.outer.clone();
        outer.update(inner_hash);
        outer.finalize().into()
    }
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    HmacSha256Key::new(key).compute(data)
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Derives a 32-byte key via PBKDF2-HMAC-SHA256 (RFC 2898, single 32-byte block).
fn pbkdf2_hmac_sha256(passphrase: &[u8], salt: &[u8], iterations: u32) -> Zeroizing<[u8; 32]> {
    let hmac = HmacSha256Key::new(passphrase);
    let mut init_msg = Vec::with_capacity(salt.len() + 4);
    init_msg.extend_from_slice(salt);
    init_msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac.compute(&init_msg);
    let mut out = u;
    for _ in 1..iterations.max(1) {
        u = hmac.compute(&u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    Zeroizing::new(out)
}

fn encrypt_bundle_with_aad(
    magic: &str,
    aad: &[u8],
    passphrase: &str,
    plaintext: &[u8],
) -> Result<EncryptedBundle, VaultError> {
    if passphrase.len() < 8 {
        return Err(VaultError::Crypto(
            "passphrase must be at least 8 characters".into(),
        ));
    }
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

    let key = pbkdf2_hmac_sha256(passphrase.as_bytes(), &salt, DEFAULT_PBKDF2_ITERATIONS);
    let cipher = Aes256Gcm::new((&*key).into());
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| VaultError::Crypto(format!("encrypt failed: {e}")))?;

    Ok(EncryptedBundle {
        magic: magic.into(),
        kdf: "pbkdf2-hmac-sha256".into(),
        iterations: DEFAULT_PBKDF2_ITERATIONS,
        salt_b64: B64.encode(salt),
        nonce_b64: B64.encode(nonce_bytes),
        ciphertext_b64: B64.encode(ciphertext),
    })
}

fn decrypt_bundle_with_aad(
    expected_magic: &str,
    aad: &[u8],
    passphrase: &str,
    bundle: &EncryptedBundle,
) -> Result<Vec<u8>, VaultError> {
    if bundle.magic != expected_magic || bundle.kdf != "pbkdf2-hmac-sha256" {
        return Err(VaultError::Crypto("unsupported encrypted bundle format".into()));
    }
    if !(10_000..=2_000_000).contains(&bundle.iterations) {
        return Err(VaultError::Crypto("invalid PBKDF2 iteration count".into()));
    }
    let salt = B64
        .decode(&bundle.salt_b64)
        .map_err(|_| VaultError::AuthFailed)?;
    let nonce_bytes = B64
        .decode(&bundle.nonce_b64)
        .map_err(|_| VaultError::AuthFailed)?;
    let ciphertext = B64
        .decode(&bundle.ciphertext_b64)
        .map_err(|_| VaultError::AuthFailed)?;
    if nonce_bytes.len() != 12 {
        return Err(VaultError::AuthFailed);
    }

    let key = pbkdf2_hmac_sha256(passphrase.as_bytes(), &salt, bundle.iterations);
    let cipher = Aes256Gcm::new((&*key).into());
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ciphertext,
                aad,
            },
        )
        .map_err(|_| VaultError::AuthFailed)
}

pub fn encrypt_with_passphrase(
    passphrase: &str,
    plaintext: &[u8],
) -> Result<EncryptedBundle, VaultError> {
    encrypt_bundle_with_aad(RECOVERY_BUNDLE_MAGIC, RECOVERY_AAD, passphrase, plaintext)
}

pub fn decrypt_with_passphrase(
    passphrase: &str,
    bundle: &EncryptedBundle,
) -> Result<Vec<u8>, VaultError> {
    decrypt_bundle_with_aad(RECOVERY_BUNDLE_MAGIC, RECOVERY_AAD, passphrase, bundle)
}

pub fn encrypt_sealed_master_key(
    passphrase: &str,
    key: &crate::MasterKey,
) -> Result<EncryptedBundle, VaultError> {
    let encoded = key.encode_b64();
    encrypt_bundle_with_aad(
        SEALED_MASTER_KEY_MAGIC,
        SEALED_MASTER_KEY_AAD,
        passphrase,
        encoded.as_bytes(),
    )
}

pub fn decrypt_sealed_master_key(
    passphrase: &str,
    bundle: &EncryptedBundle,
) -> Result<crate::MasterKey, VaultError> {
    let raw = Zeroizing::new(decrypt_bundle_with_aad(
        SEALED_MASTER_KEY_MAGIC,
        SEALED_MASTER_KEY_AAD,
        passphrase,
        bundle,
    )?);
    let encoded = std::str::from_utf8(&raw)
        .map_err(|_| VaultError::Crypto("decrypted master key is not valid UTF-8".into()))?;
    crate::MasterKey::decode_b64(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passphrase_bundle_roundtrips_and_rejects_wrong_password_or_tampering() {
        let mut bundle = encrypt_with_passphrase("correct-horse-battery", b"klyro-state").unwrap();
        let plain = decrypt_with_passphrase("correct-horse-battery", &bundle).unwrap();
        assert_eq!(plain, b"klyro-state");
        assert!(decrypt_with_passphrase("wrong-passphrase", &bundle).is_err());

        let mut raw = B64.decode(&bundle.ciphertext_b64).unwrap();
        raw[0] ^= 0x55;
        bundle.ciphertext_b64 = B64.encode(raw);
        assert!(decrypt_with_passphrase("correct-horse-battery", &bundle).is_err());
    }

    #[test]
    fn sealed_master_key_roundtrips_and_rejects_cross_magic() {
        let mk = crate::MasterKey::generate();
        let bundle = encrypt_sealed_master_key("sealed-boot-pass", &mk).unwrap();
        let decoded = decrypt_sealed_master_key("sealed-boot-pass", &bundle).unwrap();
        assert_eq!(decoded.key_id(), mk.key_id());
        assert!(decrypt_sealed_master_key("wrong-password", &bundle).is_err());
        assert!(decrypt_with_passphrase("sealed-boot-pass", &bundle).is_err());
    }
}
