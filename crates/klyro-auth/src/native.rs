use crate::rbac::{AuthenticatedUser, Role};
use crate::AuthError;
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Stored user record in `<data_dir>/auth/users.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeUserRecord {
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_role")]
    pub role: Role,
    pub password_hash: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub sessions_valid_after: u64,
}

fn default_role() -> Role {
    Role::Viewer
}

/// Public user view (never exposes `password_hash`).
#[derive(Debug, Clone, Serialize)]
pub struct NativeUserPublic {
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub created_at_ms: u64,
}

impl From<&NativeUserRecord> for NativeUserPublic {
    fn from(r: &NativeUserRecord) -> Self {
        Self {
            username: r.username.clone(),
            display_name: r.display_name.clone(),
            role: r.role,
            created_at_ms: r.created_at_ms,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct UsersFile {
    #[serde(default)]
    users: BTreeMap<String, NativeUserRecord>,
}

/// File-backed native user store compatible with `<data_dir>/auth/users.json`.
#[derive(Clone, Default)]
pub struct NativeUserStore {
    path: Option<PathBuf>,
    users: Arc<RwLock<BTreeMap<String, NativeUserRecord>>>,
}

impl NativeUserStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("auth").join("users.json");
        let users = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<UsersFile>(&raw).ok())
            .map(|f| f.users)
            .unwrap_or_default();
        Self {
            path: Some(path),
            users: Arc::new(RwLock::new(users)),
        }
    }

    pub fn has_users(&self) -> bool {
        !self.users.read().expect("users lock").is_empty()
    }

    pub fn list(&self) -> Vec<NativeUserPublic> {
        self.users
            .read()
            .expect("users lock")
            .values()
            .map(NativeUserPublic::from)
            .collect()
    }

    pub fn is_session_valid(&self, username: &str, iat: u64) -> bool {
        let Some(key) = normalize_username(username) else {
            return false;
        };
        let map = self.users.read().expect("users lock");
        let Some(rec) = map.get(&key) else {
            return false;
        };
        iat >= rec.sessions_valid_after
    }

    pub fn get_auth_user(&self, username: &str) -> Option<AuthenticatedUser> {
        let key = normalize_username(username)?;
        self.users
            .read()
            .expect("users lock")
            .get(&key)
            .map(record_to_auth_user)
    }

    pub fn verify_password(&self, username: &str, password: &str) -> Option<AuthenticatedUser> {
        let key = normalize_username(username)?;
        let rec = self.users.read().expect("users lock").get(&key).cloned()?;
        if !verify_password_hash(&rec.password_hash, password) {
            return None;
        }
        // Transparently upgrade legacy hashes (v1 SHA-256 / v2 PBKDF2) to Argon2id on login.
        if !rec.password_hash.starts_with("$argon2id$") {
            let mut map = self.users.write().expect("users lock");
            if let Some(entry) = map.get_mut(&key) {
                entry.password_hash = hash_password(password);
                let _ = self.persist_locked(&map);
            }
        }
        Some(record_to_auth_user(&rec))
    }

    pub fn create_user(
        &self,
        username: &str,
        display_name: &str,
        role: Role,
        password: &str,
    ) -> Result<NativeUserPublic, AuthError> {
        let key = normalize_username(username)
            .ok_or_else(|| AuthError::Internal("invalid username".into()))?;
        if password.len() < 8 {
            return Err(AuthError::Internal(
                "password must be at least 8 characters".into(),
            ));
        }
        let rec = NativeUserRecord {
            username: key.clone(),
            display_name: if display_name.trim().is_empty() {
                key.clone()
            } else {
                display_name.trim().to_string()
            },
            role,
            password_hash: hash_password(password),
            created_at_ms: now_unix_ms(),
            sessions_valid_after: 0,
        };
        let mut map = self.users.write().expect("users lock");
        if map.contains_key(&key) {
            return Err(AuthError::Internal(format!("user '{key}' already exists")));
        }
        map.insert(key, rec.clone());
        self.persist_locked(&map)?;
        Ok(NativeUserPublic::from(&rec))
    }

    pub fn set_password(&self, username: &str, password: &str) -> Result<(), AuthError> {
        let key = normalize_username(username)
            .ok_or_else(|| AuthError::Internal("invalid username".into()))?;
        if password.len() < 8 {
            return Err(AuthError::Internal(
                "password must be at least 8 characters".into(),
            ));
        }
        let mut map = self.users.write().expect("users lock");
        let rec = map
            .get_mut(&key)
            .ok_or_else(|| AuthError::Internal(format!("user '{key}' not found")))?;
        rec.password_hash = hash_password(password);
        rec.sessions_valid_after = now_unix_secs();
        self.persist_locked(&map)
    }

    pub fn delete_user(&self, username: &str) -> Result<bool, AuthError> {
        let Some(key) = normalize_username(username) else {
            return Ok(false);
        };
        let mut map = self.users.write().expect("users lock");
        if map.len() <= 1 && map.contains_key(&key) {
            return Err(AuthError::Internal("cannot delete the last user".into()));
        }
        let removed = map.remove(&key).is_some();
        if removed {
            self.persist_locked(&map)?;
        }
        Ok(removed)
    }

    fn persist_locked(
        &self,
        users: &BTreeMap<String, NativeUserRecord>,
    ) -> Result<(), AuthError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AuthError::Internal(format!("create auth dir: {e}")))?;
        }
        let payload = serde_json::to_string_pretty(&UsersFile {
            users: users.clone(),
        })
        .map_err(|e| AuthError::Internal(format!("serialize users: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, payload.as_bytes())
            .map_err(|e| AuthError::Internal(format!("write users temp file: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, path).map_err(|e| AuthError::Internal(format!("rename users file: {e}")))
    }
}

pub fn record_to_auth_user(rec: &NativeUserRecord) -> AuthenticatedUser {
    let groups = match rec.role {
        Role::Admin => vec!["klyro-admins".into()],
        Role::Operator => vec!["klyro-operators".into()],
        Role::Viewer => vec!["klyro-viewers".into()],
    };
    AuthenticatedUser {
        sub: format!("native:{}", rec.username),
        username: rec.username.clone(),
        email: format!("{}@local", rec.username),
        role: rec.role,
        groups,
        auth_method: "native".into(),
    }
}

fn normalize_username(raw: &str) -> Option<String> {
    let u = raw.trim().to_ascii_lowercase();
    if u.is_empty() || u.len() > 64 {
        return None;
    }
    if !u
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    {
        return None;
    }
    Some(u)
}

fn hash_password(password: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2id password hashing")
        .to_string()
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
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

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (dst, &src) in out.iter_mut().zip(u.iter()) {
            *dst ^= src;
        }
    }
    out
}

fn verify_password_hash(stored: &str, password: &str) -> bool {
    if stored.starts_with("$argon2") {
        let Ok(parsed) = PasswordHash::new(stored) else {
            return false;
        };
        return Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok();
    }
    let parts: Vec<&str> = stored.split(':').collect();
    if parts.len() == 4 && parts[0] == "v2" {
        let Ok(iters) = parts[1].parse::<u32>() else {
            return false;
        };
        if !(1_000..=2_000_000).contains(&iters) || parts[3].len() != 64 {
            return false;
        }
        let Ok(salt_bytes) = hex::decode(parts[2]) else {
            return false;
        };
        let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt_bytes, iters);
        return ct_eq(hex::encode(dk).as_bytes(), parts[3].as_bytes());
    }
    if parts.len() != 3 || parts[0] != "v1" || parts[2].len() != 64 {
        return false;
    }
    let salt_hex = parts[1];
    let expected_hex = parts[2];
    let Ok(salt_bytes) = hex::decode(salt_hex) else {
        return false;
    };
    // Accept common v1 salted SHA-256 encodings for compatibility with pre-existing users.json.
    let candidates = [
        {
            let mut h = Sha256::new();
            h.update(&salt_bytes);
            h.update(b":");
            h.update(password.as_bytes());
            hex::encode(h.finalize())
        },
        {
            let mut h = Sha256::new();
            h.update(&salt_bytes);
            h.update(password.as_bytes());
            hex::encode(h.finalize())
        },
        {
            let mut h = Sha256::new();
            h.update(salt_hex.as_bytes());
            h.update(b":");
            h.update(password.as_bytes());
            hex::encode(h.finalize())
        },
        {
            let mut h = Sha256::new();
            h.update(salt_hex.as_bytes());
            h.update(password.as_bytes());
            hex::encode(h.finalize())
        },
    ];
    candidates
        .iter()
        .any(|cand| ct_eq(cand.as_bytes(), expected_hex.as_bytes()))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AuthState;
    use axum::http::HeaderMap;

    #[test]
    fn native_user_store_persists_and_enforces_auth_over_bootstrap() {
        let dir = std::env::temp_dir().join(format!(
            "klyro_native_auth_{}_{}",
            std::process::id(),
            crate::session::random_hex_secret(4)
        ));
        let _ = fs::remove_dir_all(&dir);

        let auth = AuthState::open(&dir, b"master-key-test", None, false);
        assert!(!auth.auth_required());
        // Before any user exists, bootstrap is still allowed when enforce_auth=false.
        assert!(auth.authenticate_headers(&HeaderMap::new()).is_ok());

        let created = auth
            .users
            .create_user("Hazel", "Hazel", Role::Admin, "correct-horse-battery")
            .unwrap();
        assert_eq!(created.username, "hazel");
        assert_eq!(created.role, Role::Admin);
        assert!(auth.auth_required());
        // Once a native user exists, unauthenticated requests are rejected!
        assert!(auth.authenticate_headers(&HeaderMap::new()).is_err());

        let public_json = serde_json::to_string(&created).unwrap();
        assert!(!public_json.contains("password_hash"));

        // Reopen simulates daemon restart.
        let reopened = AuthState::open(&dir, b"master-key-test", None, false);
        assert!(reopened.auth_required());
        let user = reopened
            .users
            .verify_password("hazel", "correct-horse-battery")
            .expect("valid password must verify");
        assert_eq!(user.role, Role::Admin);
        assert_eq!(user.auth_method, "native");
        assert!(reopened.users.verify_password("hazel", "wrong").is_none());
        assert!(reopened.users.delete_user("hazel").is_err());

        // Password change rotates to Argon2id and revokes older sessions.
        let old_tok = reopened.signer.issue(&user, 3600).unwrap();
        let (_, old_iat) = reopened.signer.verify_with_iat(&old_tok).unwrap();
        reopened
            .users
            .set_password("hazel", "new-correct-horse-battery")
            .unwrap();
        assert!(!reopened.users.is_session_valid("hazel", old_iat.saturating_sub(1)));
        assert!(reopened
            .users
            .verify_password("hazel", "new-correct-horse-battery")
            .is_some());
        let raw_users = fs::read_to_string(dir.join("auth").join("users.json")).unwrap();
        assert!(raw_users.contains("\"$argon2id$"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(dir.join("auth").join("users.json")).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_v2_pbkdf2_hash_verifies_and_upgrades_to_argon2id() {
        let dir = std::env::temp_dir().join(format!(
            "klyro_native_v2_{}_{}",
            std::process::id(),
            crate::session::random_hex_secret(4)
        ));
        let auth_dir = dir.join("auth");
        fs::create_dir_all(&auth_dir).unwrap();

        let salt = [0x42u8; 16];
        let dk = pbkdf2_hmac_sha256(b"legacy-v2-password", &salt, 100_000);
        let stored_hash = format!("v2:100000:{}:{}", hex::encode(salt), hex::encode(dk));
        let users_json = serde_json::json!({
            "users": {
                "alice": {
                    "username": "alice",
                    "display_name": "Alice",
                    "role": "admin",
                    "password_hash": stored_hash,
                    "created_at_ms": 1,
                    "sessions_valid_after": 0
                }
            }
        });
        fs::write(
            auth_dir.join("users.json"),
            serde_json::to_string_pretty(&users_json).unwrap(),
        )
        .unwrap();

        let store = NativeUserStore::open(&dir);
        assert!(store.verify_password("alice", "wrong-password").is_none());
        let user = store
            .verify_password("alice", "legacy-v2-password")
            .expect("v2 PBKDF2 password must verify");
        assert_eq!(user.username, "alice");
        assert_eq!(user.role, Role::Admin);

        let upgraded = fs::read_to_string(auth_dir.join("users.json")).unwrap();
        assert!(upgraded.contains("\"$argon2id$"));

        let reopened = NativeUserStore::open(&dir);
        assert!(reopened.verify_password("alice", "legacy-v2-password").is_some());

        let _ = fs::remove_dir_all(&dir);
    }
}
