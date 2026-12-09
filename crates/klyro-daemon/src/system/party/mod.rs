pub mod media;
mod parallel_upload;
pub(crate) use parallel_upload::MAX_PARALLEL_PART_BYTES;
pub mod protocol;
mod lobbies;
mod uploads;
mod ws_ops;

use crate::system::now_unix_ms;
use klyro_auth::{GuestPassManager, PassScope};
use klyro_vault::Vault;
use protocol::{
    ActiveUploadProgress, LobbySnapshot, LobbySummary, ParticipantView, PartyGlobalConfig,
    PartyMediaItem, PendingUploadRequest, PlaybackState, ServerWsMsg,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedLobby {
    id: String,
    title: String,
    #[serde(default)]
    invite_secret: String,
    #[serde(default)]
    pin_hash: Option<String>,
    locked: bool,
    closed: bool,
    allow_member_uploads: bool,
    #[serde(default)]
    invited_uploaders: BTreeSet<String>,
    auto_approve_bytes: u64,
    max_file_bytes: u64,
    keep_media: bool,
    storage_dir: String,
    created_at_ms: u64,
    #[serde(default)]
    media_queue: Vec<PartyMediaItem>,
    #[serde(default)]
    playback: PlaybackState,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PersistedPartyState {
    #[serde(default)]
    config: PartyGlobalConfig,
    #[serde(default)]
    lobbies: BTreeMap<String, PersistedLobby>,
}

struct UploadTokenEntry {
    lobby_id: String,
    participant_id: String,
    username: String,
    filename: String,
    approved_bytes: u64,
    expires_ms: u64,
    active: bool,
    received_bytes: u64,
    completed_ranges: Vec<(u64, u64)>,
    parallel_file: Option<Arc<std::fs::File>>,
    last_progress_ms: u64,
}

#[derive(Default)]
struct LobbyRuntime {
    participants: BTreeMap<String, ParticipantView>,
    pending_approvals: Vec<PendingUploadRequest>,
    active_tokens: HashMap<String, UploadTokenEntry>,
    conn_counts: HashMap<String, usize>,
}

struct PartyInner {
    state: PersistedPartyState,
    runtimes: HashMap<String, LobbyRuntime>,
    channels: HashMap<String, broadcast::Sender<ServerWsMsg>>,
}

/// Manages LAN Watch Party lobbies, single-lobby capability tokens, upload approval queues,
/// and synchronized playback state over WebSockets.
#[derive(Clone)]
pub struct PartyManager {
    data_dir: PathBuf,
    state_path: PathBuf,
    vault: Arc<Vault>,
    passes: Arc<GuestPassManager>,
    inner: Arc<RwLock<PartyInner>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateLobbyRequest {
    pub title: String,
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub allow_member_uploads: bool,
    #[serde(default)]
    pub auto_approve_bytes: Option<u64>,
    #[serde(default)]
    pub max_file_bytes: Option<u64>,
    #[serde(default)]
    pub keep_media: Option<bool>,
    #[serde(default)]
    pub storage_dir: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateLobbyRequest {
    pub title: Option<String>,
    pub pin: Option<String>,
    pub clear_pin: Option<bool>,
    pub locked: Option<bool>,
    pub allow_member_uploads: Option<bool>,
    pub auto_approve_bytes: Option<u64>,
    pub max_file_bytes: Option<u64>,
    pub keep_media: Option<bool>,
    pub regenerate_invite: Option<bool>,
}

impl PartyManager {
    /// Opens or initializes the persistent Watch Party state under `<data_dir>/parties/state.json`.
    pub fn open(data_dir: &Path, vault: Arc<Vault>, passes: Arc<GuestPassManager>) -> Self {
        let state_path = data_dir.join("parties").join("state.json");
        let state: PersistedPartyState = std::fs::read_to_string(&state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let mut runtimes = HashMap::new();
        let mut channels = HashMap::new();
        for (id, lobby) in &state.lobbies {
            runtimes.insert(id.clone(), LobbyRuntime::default());
            let (tx, _) = broadcast::channel(256);
            channels.insert(id.clone(), tx);
            if !lobby.closed {
                let legacy = (!lobby.invite_secret.trim().is_empty()).then(|| lobby.invite_secret.clone());
                let _ = passes.ensure_linked_pass(
                    PassScope::WatchParty { lobby_id: id.clone() },
                    format!("Watch Party: {}", lobby.title),
                    legacy,
                    None,
                );
            }
        }
        Self {
            data_dir: data_dir.to_path_buf(),
            state_path,
            vault,
            passes,
            inner: Arc::new(RwLock::new(PartyInner {
                state,
                runtimes,
                channels,
            })),
        }
    }

    fn lobby_pass_meta(&self, lobby_id: &str) -> (String, bool) {
        self.passes
            .find_by_scope(|s| matches!(s, PassScope::WatchParty { lobby_id: lid } if lid == lobby_id))
            .map(|p| (p.secret, p.has_pin))
            .unwrap_or_default()
    }

    fn save_state(&self, state: &PersistedPartyState) {
        if let Some(parent) = self.state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = klyro_core::util::save_json_atomic(&self.state_path, state, None);
    }

    fn lobby_storage_dir(&self, lobby: &PersistedLobby) -> PathBuf {
        PathBuf::from(&lobby.storage_dir).join(&lobby.id)
    }

    fn build_snapshot(lobby: &PersistedLobby, rt: &LobbyRuntime, has_pin: bool) -> LobbySnapshot {
        let now = now_unix_ms();
        let active_uploads = rt
            .active_tokens
            .iter()
            .filter(|(_, t)| (t.active || t.received_bytes > 0) && t.expires_ms >= now)
            .map(|(upload_id, t)| ActiveUploadProgress {
                upload_id: upload_id.clone(),
                username: t.username.clone(),
                filename: t.filename.clone(),
                received_bytes: t.received_bytes,
                total_bytes: t.approved_bytes,
            })
            .collect();
        LobbySnapshot {
            id: lobby.id.clone(),
            title: lobby.title.clone(),
            has_pin,
            locked: lobby.locked,
            closed: lobby.closed,
            allow_member_uploads: lobby.allow_member_uploads,
            auto_approve_bytes: lobby.auto_approve_bytes,
            max_file_bytes: lobby.max_file_bytes,
            keep_media: lobby.keep_media,
            storage_dir: lobby.storage_dir.clone(),
            media_queue: lobby.media_queue.clone(),
            playback: lobby.playback.clone(),
            participants: rt.participants.values().cloned().collect(),
            pending_approvals: rt.pending_approvals.clone(),
            active_uploads,
            server_now_ms: now,
        }
    }

    fn broadcast_state(&self, g: &PartyInner, lobby_id: &str) {
        let Some(lobby) = g.state.lobbies.get(lobby_id) else {
            return;
        };
        let Some(rt) = g.runtimes.get(lobby_id) else {
            return;
        };
        let (_, has_pin) = self.lobby_pass_meta(lobby_id);
        if let Some(tx) = g.channels.get(lobby_id) {
            let _ = tx.send(ServerWsMsg::State {
                snapshot: Self::build_snapshot(lobby, rt, has_pin),
            });
        }
    }

    fn emit(&self, g: &PartyInner, lobby_id: &str, msg: ServerWsMsg) {
        if let Some(tx) = g.channels.get(lobby_id) {
            let _ = tx.send(msg);
        }
    }

    pub fn get_config(&self) -> PartyGlobalConfig {
        self.inner.read().expect("party lock").state.config.clone()
    }

    pub fn update_config(&self, next: PartyGlobalConfig) -> Result<PartyGlobalConfig, String> {
        let mut g = self.inner.write().expect("party lock");
        let auto_bytes = next.default_auto_approve_bytes.max(1024 * 1024);
        let max_bytes = next.default_max_file_bytes.max(auto_bytes);
        g.state.config = PartyGlobalConfig {
            default_auto_approve_bytes: auto_bytes,
            default_max_file_bytes: max_bytes,
            default_storage_dir: next
                .default_storage_dir
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            default_keep_media: next.default_keep_media,
        };
        self.save_state(&g.state);
        Ok(g.state.config.clone())
    }

    pub fn list_lobbies(&self) -> Vec<LobbySummary> {
        let g = self.inner.read().expect("party lock");
        let mut out: Vec<LobbySummary> = g
            .state
            .lobbies
            .values()
            .map(|l| {
                let rt = g.runtimes.get(&l.id);
                let (invite_secret, has_pin) = self.lobby_pass_meta(&l.id);
                LobbySummary {
                    id: l.id.clone(),
                    title: l.title.clone(),
                    invite_secret,
                    has_pin,
                    locked: l.locked,
                    closed: l.closed,
                    allow_member_uploads: l.allow_member_uploads,
                    auto_approve_bytes: l.auto_approve_bytes,
                    max_file_bytes: l.max_file_bytes,
                    keep_media: l.keep_media,
                    storage_dir: l.storage_dir.clone(),
                    created_at_ms: l.created_at_ms,
                    participant_count: rt
                        .map(|r| r.participants.values().filter(|p| p.connected).count())
                        .unwrap_or(0),
                    media_count: l.media_queue.len(),
                    pending_approvals: rt.map(|r| r.pending_approvals.len()).unwrap_or(0),
                }
            })
            .collect();
        out.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        out
    }

}
