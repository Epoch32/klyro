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
        self.verify_with_iat(token).map(|(user, _)| user)
    }

    pub fn verify_with_iat(&self, token: &str) -> Result<(AuthenticatedUser, u64), AuthError> {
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
        Ok((claims.user, claims.iat))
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

#[derive(Debug, Serialize, Deserialize)]
struct PersistedTokenRecord {
    id: String,
    label: String,
    role: Role,
    created_at: u64,
    secret_sha256_hex: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedApiTokens {
    #[serde(default)]
    tokens: BTreeMap<String, PersistedTokenRecord>,
}

/// Thread-safe scoped API token store (`kl_<id>_<secret>`), storing only SHA-256 digests.
/// When opened with [`ApiTokenStore::open`], token metadata and SHA-256 digests are persisted
/// atomically to `<data_dir>/auth/api_tokens.json` with `0600` permissions.
#[derive(Clone, Default)]
pub struct ApiTokenStore {
    state_path: Option<std::path::PathBuf>,
    tokens: Arc<RwLock<BTreeMap<String, ApiTokenRecord>>>,
}

impl ApiTokenStore {
    pub fn open(data_dir: &std::path::Path) -> Self {
        let state_path = data_dir.join("auth").join("api_tokens.json");
        let persisted: PersistedApiTokens = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();

        let mut loaded = BTreeMap::new();
        for (k, rec) in persisted.tokens {
            if let Ok(bytes) = hex_decode(&rec.secret_sha256_hex)
                && let Ok(secret_sha256) = <[u8; 32]>::try_from(bytes.as_slice())
            {
                loaded.insert(
                    k,
                    ApiTokenRecord {
                        id: rec.id,
                        label: rec.label,
                        role: rec.role,
                        created_at: rec.created_at,
                        secret_sha256,
                    },
                );
            }
        }

        Self {
            state_path: Some(state_path),
            tokens: Arc::new(RwLock::new(loaded)),
        }
    }

    fn flush(&self, map: &BTreeMap<String, ApiTokenRecord>) {
        let Some(path) = &self.state_path else {
            return;
        };
        let tokens = map
            .iter()
            .map(|(k, r)| {
                (
                    k.clone(),
                    PersistedTokenRecord {
                        id: r.id.clone(),
                        label: r.label.clone(),
                        role: r.role,
                        created_at: r.created_at,
                        secret_sha256_hex: hex_encode(&r.secret_sha256),
                    },
                )
            })
            .collect();
        let payload = PersistedApiTokens { tokens };
        let _ = save_json_atomic(path, &payload, Some(0o600));
    }

    pub fn create(&self, label: impl Into<String>, role: Role) -> (String, ApiTokenRecord) {
        let mut id_bytes = [0u8; 6];
        let mut secret_bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut id_bytes);
        rand::thread_rng().fill_bytes(&mut secret_bytes);

        let id = hex_encode(&id_bytes);
        let secret = hex_encode(&secret_bytes);
        let plaintext = format!("kl_{id}_{secret}");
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
            self.flush(&map);
        }
        (plaintext, record)
    }

    pub fn verify_bearer(&self, raw_token: &str) -> Option<AuthenticatedUser> {
        let stripped = raw_token.strip_prefix("kl_")?;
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
        if let Ok(mut m) = self.tokens.write() {
            let removed = m.remove(id).is_some();
            if removed {
                self.flush(&m);
            }
            removed
        } else {
            false
        }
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

use klyro_core::util::{hex_decode, save_json_atomic};
pub use klyro_core::util::hex_encode;
pub use klyro_vault::hmac_sha256;
use klyro_vault::ct_eq;

pub fn random_hex_secret(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex_encode(&buf)
}
