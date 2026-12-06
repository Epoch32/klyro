use crate::AuthError;
use crate::rbac::{AuthenticatedUser, Role};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SESSION_COOKIE_NAME: &str = "klyro_session";

#[derive(Debug, Serialize, Deserialize)]
struct SessionClaims {
    user: AuthenticatedUser,
    iat: u64,
    exp: u64,
}

/// Stateless HMAC-SHA256 session cookie signer (keyed from the cluster MasterKey).
#[derive(Clone)]
pub struct SessionSigner {
    key: [u8; 32],
}

impl SessionSigner {
    pub fn from_master_key_bytes(master_key: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"klyro-session-hmac-v1:");
        hasher.update(master_key);
        Self {
            key: hasher.finalize().into(),
        }
    }

    pub fn issue(&self, user: &AuthenticatedUser, ttl_secs: u64) -> Result<String, AuthError> {
        let now = unix_now();
        let claims = SessionClaims {
            user: user.clone(),
            iat: now,
            exp: now.saturating_add(ttl_secs),
        };
        let payload = serde_json::to_vec(&claims)
            .map_err(|e| AuthError::Internal(format!("serialize session claims: {e}")))?;
        let payload_b64 = URL_SAFE_NO_PAD.encode(&payload);
        let sig = hmac_sha256(&self.key, payload_b64.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig);
        Ok(format!("{payload_b64}.{sig_b64}"))
    }

    pub fn verify(&self, token: &str) -> Result<AuthenticatedUser, AuthError> {
        let Some((payload_b64, sig_b64)) = token.split_once('.') else {
            return Err(AuthError::InvalidSession);
        };
        let sig = URL_SAFE_NO_PAD
            .decode(sig_b64)
            .map_err(|_| AuthError::InvalidSession)?;
        let expected = hmac_sha256(&self.key, payload_b64.as_bytes());
        if !ct_eq(&sig, &expected) {
            return Err(AuthError::InvalidSession);
        }

        let payload = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| AuthError::InvalidSession)?;
        let claims: SessionClaims =
            serde_json::from_slice(&payload).map_err(|_| AuthError::InvalidSession)?;
        if unix_now() >= claims.exp {
            return Err(AuthError::SessionExpired);
        }
        Ok(claims.user)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiTokenRecord {
    pub id: String,
    pub label: String,
    pub role: Role,
    pub created_at: u64,
    #[serde(skip_serializing)]
    pub secret_sha256: [u8; 32],
}

/// Thread-safe scoped API token store (`nx_<id>_<secret>`), storing only SHA-256 digests.
#[derive(Clone, Default)]
pub struct ApiTokenStore {
    tokens: Arc<RwLock<BTreeMap<String, ApiTokenRecord>>>,
}

impl ApiTokenStore {
    pub fn create(&self, label: impl Into<String>, role: Role) -> (String, ApiTokenRecord) {
        let mut id_bytes = [0u8; 6];
        let mut secret_bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut id_bytes);
        rand::thread_rng().fill_bytes(&mut secret_bytes);

        let id = hex_encode(&id_bytes);
        let secret = hex_encode(&secret_bytes);
        let plaintext = format!("nx_{id}_{secret}");
        let digest = sha256_bytes(plaintext.as_bytes());

        let record = ApiTokenRecord {
            id: id.clone(),
            label: label.into(),
            role,
            created_at: unix_now(),
            secret_sha256: digest,
        };
        if let Ok(mut map) = self.tokens.write() {
            map.insert(id, record.clone());
        }
        (plaintext, record)
    }

    pub fn verify_bearer(&self, raw_token: &str) -> Option<AuthenticatedUser> {
        let stripped = raw_token.strip_prefix("nx_")?;
        let (id, _) = stripped.split_once('_')?;
        let candidate = sha256_bytes(raw_token.as_bytes());

        let map = self.tokens.read().ok()?;
        let record = map.get(id)?;
        if ct_eq(&record.secret_sha256, &candidate) {
            Some(AuthenticatedUser {
                sub: format!("token:{}", record.id),
                username: format!("token:{}", record.label),
                email: String::new(),
                role: record.role,
                groups: vec![format!("role:{}", record.role.as_str())],
                auth_method: "api_token".into(),
            })
        } else {
            None
        }
    }

    pub fn list(&self) -> Vec<ApiTokenRecord> {
        self.tokens
            .read()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn revoke(&self, id: &str) -> bool {
        self.tokens
            .write()
            .map(|mut m| m.remove(id).is_some())
            .unwrap_or(false)
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hasher.finalize().into()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn random_hex_secret(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex_encode(&buf)
}

/// RFC 2104 HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256_bytes(key);
        k_block[..32].copy_from_slice(&hashed);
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
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// Constant-time byte slice equality comparison.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
