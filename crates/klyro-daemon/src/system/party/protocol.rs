use crate::system::now_unix_ms;
use klyro_core::util::{hex_decode, hex_encode};
use klyro_vault::{SealedSecret, Vault, ct_eq, hmac_sha256};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::Read;

pub(crate) const GUEST_SESSION_AAD: &str = "party/guest-session-v1";
pub(crate) const UPLOAD_TOKEN_AAD: &str = "party/upload-token-v1";
pub(crate) const DEFAULT_AUTO_APPROVE_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
pub(crate) const DEFAULT_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024 * 1024; // 50 GiB
pub(crate) const TOKEN_TTL_MS: u64 = 12 * 3600 * 1000;
pub(crate) const UPLOAD_TOKEN_TTL_MS: u64 = 2 * 3600 * 1000;

/// Generates cryptographically random hex strings backed by `/dev/urandom`.
pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes.max(8)];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut buf).is_ok()
    {
        return hex_encode(&buf);
    }
    let fallback = format!(
        "{}-{}-{}",
        now_unix_ms(),
        std::process::id(),
        num_bytes
    );
    hex_encode(&hmac_sha256(b"klyro-party-fallback", fallback.as_bytes())[..num_bytes.min(32)])
}

/// Computes a deterministic keyed digest for comparing optional lobby PINs.
pub fn hash_pin(pin: &str) -> String {
    hex_encode(&hmac_sha256(b"klyro-party-pin-v1", pin.as_bytes()))
}

/// Constant-time comparison helper for invite secrets and PIN digests.
pub fn verify_secret(expected: &str, candidate: &str) -> bool {
    ct_eq(expected.as_bytes(), candidate.as_bytes())
}

/// Seals a typed token payload inside the daemon Vault under domain-separated AAD.
pub fn seal_token<T: Serialize>(vault: &Vault, aad: &str, claims: &T) -> Result<String, String> {
    let json = serde_json::to_vec(claims).map_err(|e| e.to_string())?;
    let sealed = vault
        .seal(aad, &json)
        .map_err(|e| format!("failed to seal token: {e}"))?;
    let wrapped = serde_json::to_vec(&sealed).map_err(|e| e.to_string())?;
    Ok(hex_encode(&wrapped))
}

/// Unseals and verifies a previously sealed token payload.
pub fn unseal_token<T: DeserializeOwned>(
    vault: &Vault,
    aad: &str,
    token: &str,
) -> Result<T, String> {
    let raw = hex_decode(token.trim()).map_err(|_| "malformed token encoding".to_string())?;
    let sealed: SealedSecret =
        serde_json::from_slice(&raw).map_err(|_| "malformed token envelope".to_string())?;
    let plain = vault
        .unseal(aad, &sealed)
        .map_err(|_| "invalid or tampered token".to_string())?;
    serde_json::from_slice(&plain).map_err(|_| "corrupt token payload".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestSessionClaims {
    pub lobby_id: String,
    pub participant_id: String,
    pub username: String,
    pub is_admin: bool,
    pub expires_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadTokenClaims {
    pub upload_id: String,
    pub lobby_id: String,
    pub participant_id: String,
    pub filename: String,
    pub approved_bytes: u64,
    pub expires_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartyGlobalConfig {
    #[serde(default = "default_auto_approve_bytes")]
    pub default_auto_approve_bytes: u64,
    #[serde(default = "default_max_file_bytes")]
    pub default_max_file_bytes: u64,
    #[serde(default)]
    pub default_storage_dir: Option<String>,
    #[serde(default)]
    pub default_keep_media: bool,
}

fn default_auto_approve_bytes() -> u64 {
    DEFAULT_AUTO_APPROVE_BYTES
}

fn default_max_file_bytes() -> u64 {
    DEFAULT_MAX_FILE_BYTES
}

impl Default for PartyGlobalConfig {
    fn default() -> Self {
        Self {
            default_auto_approve_bytes: DEFAULT_AUTO_APPROVE_BYTES,
            default_max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            default_storage_dir: None,
            default_keep_media: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub index: usize,
    pub language: String,
    pub title: String,
    pub vtt_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaResolutionInfo {
    pub coded_width: u32,
    pub coded_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub sar: String,
    pub dar: String,
    pub dar_ratio: f64,
    pub fps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartyMediaItem {
    pub id: String,
    pub title: String,
    pub filename: String,
    pub size_bytes: u64,
    pub uploaded_by: String,
    pub uploaded_by_id: String,
    pub uploaded_at_ms: u64,
    pub original_file: String,
    #[serde(default)]
    pub stream_file: String,
    #[serde(default = "default_stream_mime")]
    pub stream_mime: String,
    #[serde(default = "default_probe_status")]
    pub status: String, // "probing" | "transcoding" | "ready" | "error"
    #[serde(default)]
    pub status_note: String,
    #[serde(default)]
    pub prepare_pct: u8,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub video_codec: String,
    #[serde(default)]
    pub audio_codec: String,
    #[serde(default)]
    pub resolution: MediaResolutionInfo,
    #[serde(default)]
    pub subtitles: Vec<SubtitleTrack>,
}

fn default_stream_mime() -> String {
    "video/mp4".into()
}

fn default_probe_status() -> String {
    "probing".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackState {
    pub media_id: Option<String>,
    pub paused: bool,
    pub base_position_secs: f64,
    #[serde(default = "default_rate")]
    pub rate: f64,
    pub updated_server_ms: u64,
    pub target_start_server_ms: u64,
    pub seq: u64,
}

fn default_rate() -> f64 {
    1.0
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            media_id: None,
            paused: true,
            base_position_secs: 0.0,
            rate: 1.0,
            updated_server_ms: now_unix_ms(),
            target_start_server_ms: now_unix_ms(),
            seq: 1,
        }
    }
}

impl PlaybackState {
    /// Computes the authoritative media timestamp at `server_ms`.
    pub fn position_at(&self, server_ms: u64) -> f64 {
        if self.paused || server_ms <= self.target_start_server_ms {
            return self.base_position_secs.max(0.0);
        }
        let elapsed = (server_ms - self.target_start_server_ms) as f64 / 1000.0;
        (self.base_position_secs + elapsed * self.rate).max(0.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticipantView {
    pub id: String,
    pub username: String,
    pub is_admin: bool,
    pub connected: bool,
    pub rtt_ms: f64,
    pub clock_offset_ms: f64,
    pub position_secs: f64,
    pub buffering: bool,
    pub ready_state: u8,
    pub can_upload: bool,
    pub upload_prompted: bool,
    pub kicked: bool,
    pub joined_at_ms: u64,
    pub last_seen_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUploadRequest {
    pub request_id: String,
    pub participant_id: String,
    pub username: String,
    pub filename: String,
    pub size_bytes: u64,
    pub mime: String,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveUploadProgress {
    pub upload_id: String,
    pub username: String,
    pub filename: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LobbySummary {
    pub id: String,
    pub title: String,
    pub invite_secret: String,
    pub has_pin: bool,
    pub locked: bool,
    pub closed: bool,
    pub allow_member_uploads: bool,
    pub auto_approve_bytes: u64,
    pub max_file_bytes: u64,
    pub keep_media: bool,
    pub storage_dir: String,
    pub created_at_ms: u64,
    pub participant_count: usize,
    pub media_count: usize,
    pub pending_approvals: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct LobbySnapshot {
    pub id: String,
    pub title: String,
    pub has_pin: bool,
    pub locked: bool,
    pub closed: bool,
    pub allow_member_uploads: bool,
    pub auto_approve_bytes: u64,
    pub max_file_bytes: u64,
    pub keep_media: bool,
    pub storage_dir: String,
    pub media_queue: Vec<PartyMediaItem>,
    pub playback: PlaybackState,
    pub participants: Vec<ParticipantView>,
    pub pending_approvals: Vec<PendingUploadRequest>,
    pub active_uploads: Vec<ActiveUploadProgress>,
    pub server_now_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ClientWsMsg {
    Ping {
        client_tx_ms: f64,
        seq: u64,
    },
    ClientTelemetry {
        rtt_ms: f64,
        clock_offset_ms: f64,
        position_secs: f64,
        buffering: bool,
        ready_state: u8,
    },
    UploadRequest {
        request_id: String,
        filename: String,
        size_bytes: u64,
        #[serde(default)]
        mime: String,
    },
    ApproveUpload {
        request_id: String,
        approve: bool,
    },
    GrantUpload {
        participant_id: String,
        allow: bool,
        #[serde(default)]
        prompt: bool,
    },
    SetAllowAllUploads {
        allow: bool,
    },
    Play {
        #[serde(default)]
        position_secs: Option<f64>,
    },
    Pause {
        #[serde(default)]
        position_secs: Option<f64>,
    },
    Seek {
        position_secs: f64,
    },
    SetRate {
        rate: f64,
    },
    SelectMedia {
        media_id: String,
    },
    RemoveMedia {
        media_id: String,
    },
    SetLocked {
        locked: bool,
    },
    KickParticipant {
        participant_id: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ServerWsMsg {
    State {
        snapshot: LobbySnapshot,
    },
    UploadAuthorized {
        target_participant_id: String,
        request_id: String,
        upload_id: String,
        upload_token: String,
        upload_url: String,
        approved_bytes: u64,
    },
    UploadPendingApproval {
        target_participant_id: String,
        request_id: String,
        filename: String,
        size_bytes: u64,
        threshold_bytes: u64,
    },
    UploadRejected {
        target_participant_id: String,
        request_id: String,
        reason: String,
    },
    UploadInvited {
        target_participant_id: String,
        by: String,
    },
    Error {
        target_participant_id: Option<String>,
        message: String,
    },
    Kicked {
        target_participant_id: String,
        reason: String,
    },
    Closed {
        reason: String,
    },
}
