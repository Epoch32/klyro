pub use crate::pass_types::{
    CreateGuestPassRequest, GuestPassPublicInfo, GuestPassRecord, GuestPassSessionClaims,
    GuestPassSummary, PassScope, UpdateGuestPassRequest,
};
use klyro_core::util::{hex_decode, hex_encode, save_json_atomic};
use klyro_vault::{SealedSecret, Vault, ct_eq, hmac_sha256};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const PASS_SESSION_AAD: &str = "klyro-auth/guest-pass-session-v1";
const DEFAULT_PASS_SESSION_TTL_MS: u64 = 12 * 3600 * 1000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn generate_pass_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len.max(8)];
    rand::thread_rng().fill_bytes(&mut buf);
    hex_encode(&buf)
}

pub fn hash_pass_pin(pin: &str) -> String {
    hex_encode(&hmac_sha256(b"klyro-auth-pass-pin-v1", pin.as_bytes()))
}

pub fn verify_pass_secret(expected: &str, candidate: &str) -> bool {
    !expected.is_empty() && ct_eq(expected.as_bytes(), candidate.as_bytes())
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedPasses {
    #[serde(default)]
    passes: BTreeMap<String, GuestPassRecord>,
}

/// Centralized, Vault-backed Guest Pass store unifying capability links across Watch Party,
/// TV Wallboard, Game Night portals, and scoped NAS File Drop folders.
#[derive(Clone)]
pub struct GuestPassManager {
    state_path: PathBuf,
    vault: Arc<Vault>,
    inner: Arc<RwLock<PersistedPasses>>,
}

fn summarize(rec: &GuestPassRecord, now: u64) -> GuestPassSummary {
    let expired = rec.expires_ms.is_some_and(|exp| now >= exp);
    let exhausted = rec.max_uses.is_some_and(|max| rec.uses >= max);
    let active = !rec.revoked && !expired && !exhausted;
    GuestPassSummary {
        id: rec.id.clone(),
        label: rec.label.clone(),
        scope: rec.scope.clone(),
        secret: rec.secret.clone(),
        has_pin: rec.pin_hash.is_some(),
        expires_ms: rec.expires_ms,
        max_uses: rec.max_uses,
        uses: rec.uses,
        revoked: rec.revoked,
        expired,
        exhausted,
        active,
        created_at_ms: rec.created_at_ms,
        last_used_ms: rec.last_used_ms,
    }
}

fn check_usable(rec: &GuestPassRecord, now: u64) -> Result<(), String> {
    if rec.revoked {
        return Err("This guest pass has been revoked".into());
    }
    if rec.expires_ms.is_some_and(|exp| now >= exp) {
        return Err("This guest pass has expired".into());
    }
    if rec.max_uses.is_some_and(|max| rec.uses >= max) {
        return Err("This guest pass reached its maximum uses".into());
    }
    Ok(())
}

impl GuestPassManager {
    pub fn open(data_dir: &Path, vault: Arc<Vault>) -> Arc<Self> {
        let state_path = data_dir.join("auth").join("guest_passes.json");
        let state: PersistedPasses = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Arc::new(Self {
            state_path,
            vault,
            inner: Arc::new(RwLock::new(state)),
        })
    }

    fn save(&self, state: &PersistedPasses) {
        if let Some(parent) = self.state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = save_json_atomic(&self.state_path, state, Some(0o600));
    }

    pub fn list(&self) -> Vec<GuestPassSummary> {
        let now = now_ms();
        let g = self.inner.read().expect("guest pass lock");
        let mut out: Vec<_> = g.passes.values().map(|r| summarize(r, now)).collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        out
    }

    pub fn get_by_id(&self, pass_id: &str) -> Option<GuestPassSummary> {
        let now = now_ms();
        let g = self.inner.read().expect("guest pass lock");
        g.passes.get(pass_id).map(|r| summarize(r, now))
    }

    pub fn find_by_scope<F>(&self, pred: F) -> Option<GuestPassSummary>
    where
        F: Fn(&PassScope) -> bool,
    {
        let now = now_ms();
        let g = self.inner.read().expect("guest pass lock");
        g.passes
            .values()
            .filter(|r| pred(&r.scope))
            .map(|r| summarize(r, now))
            .max_by_key(|s| (s.active, s.created_at_ms))
    }

    pub fn create(&self, req: CreateGuestPassRequest) -> Result<GuestPassSummary, String> {
        let label = req.label.trim();
        if label.is_empty() {
            return Err("Pass label is required".into());
        }
        let now = now_ms();
        let id = format!("pass-{}", generate_pass_hex(6));
        let rec = GuestPassRecord {
            id: id.clone(),
            label: label.chars().take(100).collect(),
            scope: req.scope,
            secret: generate_pass_hex(16),
            pin_hash: req
                .pin
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(hash_pass_pin),
            expires_ms: req
                .expires_in_hours
                .filter(|&h| h > 0)
                .map(|h| now.saturating_add(h.saturating_mul(3600 * 1000))),
            max_uses: req.max_uses.filter(|&m| m > 0),
            uses: 0,
            revoked: false,
            created_at_ms: now,
            last_used_ms: None,
        };
        let mut g = self.inner.write().expect("guest pass lock");
        let summary = summarize(&rec, now);
        g.passes.insert(id, rec);
        self.save(&g);
        Ok(summary)
    }

    /// Creates or links a deterministic pass for a built-in resource (e.g. Wallboard or Watch Party).
    pub fn ensure_linked_pass(
        &self,
        scope: PassScope,
        label: String,
        legacy_secret: Option<String>,
        pin: Option<&str>,
    ) -> GuestPassSummary {
        let now = now_ms();
        let mut g = self.inner.write().expect("guest pass lock");
        if let Some(existing) = g.passes.values().find(|r| r.scope == scope) {
            return summarize(existing, now);
        }
        let id = format!("pass-{}", generate_pass_hex(6));
        let secret = legacy_secret
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| generate_pass_hex(16));
        let rec = GuestPassRecord {
            id: id.clone(),
            label: label.chars().take(100).collect(),
            scope,
            secret,
            pin_hash: pin.map(str::trim).filter(|p| !p.is_empty()).map(hash_pass_pin),
            expires_ms: None,
            max_uses: None,
            uses: 0,
            revoked: false,
            created_at_ms: now,
            last_used_ms: None,
        };
        let summary = summarize(&rec, now);
        g.passes.insert(id, rec);
        self.save(&g);
        summary
    }

    pub fn update(&self, pass_id: &str, req: UpdateGuestPassRequest) -> Result<GuestPassSummary, String> {
        let now = now_ms();
        let mut g = self.inner.write().expect("guest pass lock");
        let rec = g
            .passes
            .get_mut(pass_id)
            .ok_or_else(|| format!("Guest pass '{pass_id}' not found"))?;
        if let Some(lbl) = req.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            rec.label = lbl.chars().take(100).collect();
        }
        if req.clear_pin.unwrap_or(false) {
            rec.pin_hash = None;
        } else if let Some(pin) = req.pin.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            rec.pin_hash = Some(hash_pass_pin(pin));
        }
        if req.clear_expiry.unwrap_or(false) {
            rec.expires_ms = None;
        } else if let Some(hours) = req.expires_in_hours.filter(|&h| h > 0) {
            rec.expires_ms = Some(now.saturating_add(hours.saturating_mul(3600 * 1000)));
        }
        if req.clear_max_uses.unwrap_or(false) {
            rec.max_uses = None;
        } else if let Some(max_u) = req.max_uses.filter(|&m| m > 0) {
            rec.max_uses = Some(max_u);
        }
        if let Some(revoked) = req.revoked {
            rec.revoked = revoked;
        }
        let summary = summarize(rec, now);
        self.save(&g);
        Ok(summary)
    }

    pub fn rotate_secret(&self, pass_id: &str) -> Result<GuestPassSummary, String> {
        let now = now_ms();
        let mut g = self.inner.write().expect("guest pass lock");
        let rec = g
            .passes
            .get_mut(pass_id)
            .ok_or_else(|| format!("Guest pass '{pass_id}' not found"))?;
        rec.secret = generate_pass_hex(16);
        rec.revoked = false;
        let summary = summarize(rec, now);
        self.save(&g);
        Ok(summary)
    }

    pub fn delete(&self, pass_id: &str) -> Result<(), String> {
        let mut g = self.inner.write().expect("guest pass lock");
        if g.passes.remove(pass_id).is_none() {
            return Err(format!("Guest pass '{pass_id}' not found"));
        }
        self.save(&g);
        Ok(())
    }

    pub fn delete_by_scope<F>(&self, pred: F)
    where
        F: Fn(&PassScope) -> bool,
    {
        let mut g = self.inner.write().expect("guest pass lock");
        let before = g.passes.len();
        g.passes.retain(|_, r| !pred(&r.scope));
        if g.passes.len() != before {
            self.save(&g);
        }
    }

    /// Verifies a raw pass secret for passive capability viewers (such as TV Wallboard)
    /// without incrementing redemption counters.
    pub fn verify_secret_for_scope<F>(&self, secret: &str, pred: F) -> Result<GuestPassSummary, String>
    where
        F: Fn(&PassScope) -> bool,
    {
        let cand = secret.trim();
        if cand.is_empty() {
            return Err("Guest pass secret required".into());
        }
        let now = now_ms();
        let g = self.inner.read().expect("guest pass lock");
        for rec in g.passes.values() {
            if pred(&rec.scope) && verify_pass_secret(&rec.secret, cand) {
                check_usable(rec, now)?;
                return Ok(summarize(rec, now));
            }
        }
        Err("Invalid or expired guest pass key".into())
    }

    pub fn get_public_info(&self, pass_id: &str, secret: &str) -> Result<GuestPassPublicInfo, String> {
        let now = now_ms();
        let g = self.inner.read().expect("guest pass lock");
        let rec = g
            .passes
            .get(pass_id)
            .ok_or_else(|| "Guest pass not found".to_string())?;
        if !verify_pass_secret(&rec.secret, secret.trim()) {
            return Err("Invalid guest pass link".into());
        }
        let summary = summarize(rec, now);
        let (allow_upload, allow_wake, max_file_bytes) = match &rec.scope {
            PassScope::NasFolder {
                allow_upload,
                max_file_bytes,
                ..
            } => (*allow_upload, false, *max_file_bytes),
            PassScope::GameServer { allow_wake, .. } => (false, *allow_wake, 0),
            PassScope::CarDevice {
                allow_vm_wake,
                allow_dashcam_upload,
            } => (*allow_dashcam_upload, *allow_vm_wake, 0),
            _ => (false, false, 0),
        };
        Ok(GuestPassPublicInfo {
            id: rec.id.clone(),
            label: rec.label.clone(),
            kind: rec.scope.kind_name().to_string(),
            requires_pin: rec.pin_hash.is_some(),
            active: summary.active,
            allow_upload,
            allow_wake,
            max_file_bytes,
            expires_ms: rec.expires_ms,
        })
    }

    pub fn seal_claims(&self, claims: &GuestPassSessionClaims) -> Result<String, String> {
        let json = serde_json::to_vec(claims).map_err(|e| e.to_string())?;
        let sealed = self
            .vault
            .seal(PASS_SESSION_AAD, &json)
            .map_err(|e| format!("failed to seal guest pass token: {e}"))?;
        let wrapped = serde_json::to_vec(&sealed).map_err(|e| e.to_string())?;
        Ok(hex_encode(&wrapped))
    }

    pub fn issue_system_session(
        &self,
        pass_id: Option<String>,
        scope: PassScope,
        subject_id: String,
        display_name: String,
        is_admin: bool,
        ttl_ms: Option<u64>,
    ) -> Result<(String, GuestPassSessionClaims), String> {
        let now = now_ms();
        let claims = GuestPassSessionClaims {
            pass_id: pass_id.unwrap_or_default(),
            scope,
            subject_id,
            display_name,
            is_admin,
            expires_ms: now.saturating_add(ttl_ms.unwrap_or(DEFAULT_PASS_SESSION_TTL_MS)),
        };
        let token = self.seal_claims(&claims)?;
        Ok((token, claims))
    }

    /// Redeems a Guest Pass secret + optional PIN, increments `uses`, and mints a scoped session token.
    pub fn redeem(
        &self,
        pass_id: &str,
        secret: &str,
        pin: Option<&str>,
        subject_id: String,
        display_name: String,
    ) -> Result<(String, GuestPassSessionClaims), String> {
        let now = now_ms();
        let mut g = self.inner.write().expect("guest pass lock");
        let rec = g
            .passes
            .get_mut(pass_id)
            .ok_or_else(|| "Guest pass not found".to_string())?;
        if !verify_pass_secret(&rec.secret, secret.trim()) {
            return Err("Invalid guest pass link".into());
        }
        check_usable(rec, now)?;
        if let Some(expected_hash) = &rec.pin_hash {
            let cand_hash = hash_pass_pin(pin.unwrap_or("").trim());
            if !verify_pass_secret(expected_hash, &cand_hash) {
                return Err("Incorrect PIN".into());
            }
        }
        rec.uses = rec.uses.saturating_add(1);
        rec.last_used_ms = Some(now);
        let claims = GuestPassSessionClaims {
            pass_id: rec.id.clone(),
            scope: rec.scope.clone(),
            subject_id,
            display_name,
            is_admin: false,
            expires_ms: now.saturating_add(DEFAULT_PASS_SESSION_TTL_MS),
        };
        self.save(&g);
        drop(g);
        let token = self.seal_claims(&claims)?;
        Ok((token, claims))
    }

    pub fn verify_session<F>(&self, token: &str, scope_check: F) -> Result<GuestPassSessionClaims, String>
    where
        F: Fn(&PassScope) -> bool,
    {
        let raw = hex_decode(token.trim()).map_err(|_| "malformed token encoding".to_string())?;
        let sealed: SealedSecret =
            serde_json::from_slice(&raw).map_err(|_| "malformed token envelope".to_string())?;
        let plain = self
            .vault
            .unseal(PASS_SESSION_AAD, &sealed)
            .map_err(|_| "invalid or tampered guest pass token".to_string())?;
        let claims: GuestPassSessionClaims =
            serde_json::from_slice(&plain).map_err(|_| "corrupt token payload".to_string())?;
        let now = now_ms();
        if now >= claims.expires_ms {
            return Err("guest session expired; please rejoin".into());
        }
        if !scope_check(&claims.scope) {
            return Err("guest pass token does not cover this resource".into());
        }
        if !claims.pass_id.is_empty() {
            let g = self.inner.read().expect("guest pass lock");
            let rec = g
                .passes
                .get(&claims.pass_id)
                .ok_or_else(|| "guest pass has been deleted".to_string())?;
            if rec.revoked || rec.expires_ms.is_some_and(|exp| now >= exp) {
                return Err("guest pass is no longer active".into());
            }
        }
        Ok(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_vault::MasterKey;

    #[test]
    fn guest_pass_pin_expiry_max_uses_and_scope_enforcement() {
        let dir = std::env::temp_dir().join(format!("klyro_passes_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let mgr = GuestPassManager::open(&dir, vault);

        let created = mgr
            .create(CreateGuestPassRequest {
                label: "Trip Drop".into(),
                scope: PassScope::NasFolder {
                    path: "/srv/nas/trip".into(),
                    allow_upload: true,
                    max_file_bytes: 1024 * 1024,
                },
                pin: Some("4321".into()),
                expires_in_hours: Some(24),
                max_uses: Some(1),
            })
            .unwrap();
        assert!(created.active);
        assert!(created.has_pin);

        // Wrong secret / wrong PIN must fail
        assert!(mgr.redeem(&created.id, "wrong", Some("4321"), "u1".into(), "Alex".into()).is_err());
        assert!(mgr.redeem(&created.id, &created.secret, Some("0000"), "u1".into(), "Alex".into()).is_err());

        // Valid redemption works once and blocks second redemption after max_uses=1
        let (tok, claims) = mgr
            .redeem(&created.id, &created.secret, Some("4321"), "u1".into(), "Alex".into())
            .unwrap();
        assert_eq!(claims.display_name, "Alex");
        assert!(mgr.redeem(&created.id, &created.secret, Some("4321"), "u2".into(), "Bob".into()).is_err());

        // Scoped token only verifies for NasFolder /srv/nas/trip, NOT Wallboard or other folders
        assert!(mgr.verify_session(&tok, |s| matches!(s, PassScope::Wallboard)).is_err());
        assert!(
            mgr.verify_session(&tok, |s| matches!(
                s,
                PassScope::NasFolder { path, .. } if path == "/srv/nas/trip"
            ))
            .is_ok()
        );

        // Revoking invalidates already-minted session tokens immediately
        mgr.update(
            &created.id,
            UpdateGuestPassRequest {
                revoked: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(mgr.verify_session(&tok, |_| true).is_err());

        // Pausing a linked pass must not cause ensure_linked_pass to spawn a duplicate
        let linked = mgr.ensure_linked_pass(PassScope::Wallboard, "TV".into(), None, None);
        mgr.update(
            &linked.id,
            UpdateGuestPassRequest {
                revoked: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let again = mgr.ensure_linked_pass(PassScope::Wallboard, "TV".into(), None, None);
        assert_eq!(again.id, linked.id);
        assert!(again.revoked);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
