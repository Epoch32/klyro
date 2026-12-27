use crate::AuthError;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use uuid::Uuid;
use webauthn_rs::prelude::*;

const CEREMONY_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PasskeysFile {
    #[serde(default)]
    by_user: BTreeMap<String, Vec<Passkey>>,
}

struct PendingReg {
    username: String,
    rp_id: String,
    rp_origin: String,
    state: PasskeyRegistration,
    created_at: Instant,
}

struct PendingAuth {
    username: String,
    rp_id: String,
    rp_origin: String,
    state: PasskeyAuthentication,
    created_at: Instant,
}

/// File-backed WebAuthn passkey store compatible with `<data_dir>/auth/passkeys.json`.
#[derive(Clone, Default)]
pub struct PasskeyStore {
    path: Option<PathBuf>,
    by_user: Arc<RwLock<BTreeMap<String, Vec<Passkey>>>>,
    reg_states: Arc<Mutex<HashMap<String, PendingReg>>>,
    auth_states: Arc<Mutex<HashMap<String, PendingAuth>>>,
}

impl PasskeyStore {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("auth").join("passkeys.json");
        let by_user = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PasskeysFile>(&raw).ok())
            .map(|f| f.by_user)
            .unwrap_or_default();
        Self {
            path: Some(path),
            by_user: Arc::new(RwLock::new(by_user)),
            reg_states: Arc::new(Mutex::new(HashMap::new())),
            auth_states: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn count_for(&self, username: &str) -> usize {
        let key = username.trim().to_ascii_lowercase();
        self.by_user
            .read()
            .expect("passkeys lock")
            .get(&key)
            .map(|v| v.len())
            .unwrap_or(0)
    }

    pub fn clear_for(&self, username: &str) -> Result<bool, AuthError> {
        let key = username.trim().to_ascii_lowercase();
        let mut map = self.by_user.write().expect("passkeys lock");
        let removed = map.remove(&key).is_some();
        if removed {
            self.persist_locked(&map)?;
        }
        Ok(removed)
    }

    pub fn start_registration(
        &self,
        username: &str,
        display_name: &str,
        rp_id: &str,
        rp_origin: &str,
    ) -> Result<(String, CreationChallengeResponse), AuthError> {
        let key = username.trim().to_ascii_lowercase();
        let webauthn = build_webauthn(rp_id, rp_origin)?;
        let existing_ids: Vec<CredentialID> = self
            .by_user
            .read()
            .expect("passkeys lock")
            .get(&key)
            .map(|list| list.iter().map(|pk| pk.cred_id().clone()).collect())
            .unwrap_or_default();
        let exclude = if existing_ids.is_empty() {
            None
        } else {
            Some(existing_ids)
        };
        let (ccr, reg_state) = webauthn
            .start_passkey_registration(user_uuid(&key), &key, display_name, exclude)
            .map_err(|e| AuthError::Internal(format!("passkey register start: {e}")))?;

        let cid = Uuid::new_v4().to_string();
        let mut pending = self.reg_states.lock().expect("reg states lock");
        prune_expired(&mut pending, |v| v.created_at);
        pending.insert(
            cid.clone(),
            PendingReg {
                username: key,
                rp_id: rp_id.to_string(),
                rp_origin: rp_origin.to_string(),
                state: reg_state,
                created_at: Instant::now(),
            },
        );
        Ok((cid, ccr))
    }

    pub fn finish_registration(
        &self,
        challenge_id: &str,
        expected_username: &str,
        reg: &RegisterPublicKeyCredential,
    ) -> Result<usize, AuthError> {
        let pending = self
            .reg_states
            .lock()
            .expect("reg states lock")
            .remove(challenge_id)
            .ok_or(AuthError::InvalidState)?;
        if pending.created_at.elapsed() > CEREMONY_TTL {
            return Err(AuthError::InvalidState);
        }
        let user_key = expected_username.trim().to_ascii_lowercase();
        if pending.username != user_key {
            return Err(AuthError::Forbidden("passkey registration user mismatch".into()));
        }
        let webauthn = build_webauthn(&pending.rp_id, &pending.rp_origin)?;
        let pk = webauthn
            .finish_passkey_registration(reg, &pending.state)
            .map_err(|e| AuthError::Internal(format!("passkey register finish: {e}")))?;

        let mut map = self.by_user.write().expect("passkeys lock");
        let list = map.entry(user_key).or_default();
        list.push(pk);
        let count = list.len();
        self.persist_locked(&map)?;
        Ok(count)
    }

    pub fn start_authentication(
        &self,
        username: &str,
        rp_id: &str,
        rp_origin: &str,
    ) -> Result<(String, RequestChallengeResponse), AuthError> {
        let key = username.trim().to_ascii_lowercase();
        let creds = self
            .by_user
            .read()
            .expect("passkeys lock")
            .get(&key)
            .cloned()
            .unwrap_or_default();
        if creds.is_empty() {
            return Err(AuthError::Unauthenticated);
        }
        let webauthn = build_webauthn(rp_id, rp_origin)?;
        let (rcr, auth_state) = webauthn
            .start_passkey_authentication(&creds)
            .map_err(|e| AuthError::Internal(format!("passkey auth start: {e}")))?;

        let cid = Uuid::new_v4().to_string();
        let mut pending = self.auth_states.lock().expect("auth states lock");
        prune_expired(&mut pending, |v| v.created_at);
        pending.insert(
            cid.clone(),
            PendingAuth {
                username: key,
                rp_id: rp_id.to_string(),
                rp_origin: rp_origin.to_string(),
                state: auth_state,
                created_at: Instant::now(),
            },
        );
        Ok((cid, rcr))
    }

    pub fn finish_authentication(
        &self,
        challenge_id: &str,
        auth: &PublicKeyCredential,
    ) -> Result<String, AuthError> {
        let pending = self
            .auth_states
            .lock()
            .expect("auth states lock")
            .remove(challenge_id)
            .ok_or(AuthError::InvalidState)?;
        if pending.created_at.elapsed() > CEREMONY_TTL {
            return Err(AuthError::InvalidState);
        }
        let webauthn = build_webauthn(&pending.rp_id, &pending.rp_origin)?;
        let auth_result = webauthn
            .finish_passkey_authentication(auth, &pending.state)
            .map_err(|_| AuthError::Unauthenticated)?;

        let mut map = self.by_user.write().expect("passkeys lock");
        if let Some(creds) = map.get_mut(&pending.username) {
            for pk in creds.iter_mut() {
                pk.update_credential(&auth_result);
            }
            let _ = self.persist_locked(&map);
        }
        Ok(pending.username)
    }

    fn persist_locked(&self, by_user: &BTreeMap<String, Vec<Passkey>>) -> Result<(), AuthError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AuthError::Internal(format!("create auth dir: {e}")))?;
        }
        let payload = serde_json::to_string_pretty(&PasskeysFile {
            by_user: by_user.clone(),
        })
        .map_err(|e| AuthError::Internal(format!("serialize passkeys: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, payload.as_bytes())
            .map_err(|e| AuthError::Internal(format!("write passkeys temp file: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, path).map_err(|e| AuthError::Internal(format!("rename passkeys file: {e}")))
    }
}

pub fn rp_from_headers(headers: &HeaderMap) -> Result<(String, String), AuthError> {
    let host_raw = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::Internal("missing Host header for WebAuthn".into()))?;
    let rp_id = host_raw.split(':').next().unwrap_or(host_raw).to_ascii_lowercase();
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| {
            if rp_id == "localhost" || rp_id == "127.0.0.1" {
                "http".into()
            } else {
                "https".into()
            }
        });
    let rp_origin = format!("{proto}://{host_raw}");
    Ok((rp_id, rp_origin))
}

fn build_webauthn(rp_id: &str, rp_origin: &str) -> Result<Webauthn, AuthError> {
    let origin = Url::parse(rp_origin)
        .map_err(|e| AuthError::Internal(format!("invalid WebAuthn origin '{rp_origin}': {e}")))?;
    WebauthnBuilder::new(rp_id, &origin)
        .map_err(|e| AuthError::Internal(format!("webauthn builder: {e}")))?
        .rp_name("Klyro")
        .build()
        .map_err(|e| AuthError::Internal(format!("webauthn build: {e}")))
}

fn user_uuid(username: &str) -> Uuid {
    let digest = Sha256::digest(format!("klyro-webauthn-user:{username}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}

fn prune_expired<T>(map: &mut HashMap<String, T>, created: impl Fn(&T) -> Instant) {
    map.retain(|_, v| created(v).elapsed() <= CEREMONY_TTL);
}
