use super::{CreateLobbyRequest, LobbyRuntime, PersistedLobby, PartyManager, UpdateLobbyRequest};
use super::protocol::{
    GuestSessionClaims, LobbySnapshot, LobbySummary, ParticipantView, PlaybackState, ServerWsMsg,
    random_hex,
};
use klyro_host_ops::now_unix_ms;
use klyro_auth::{GuestPassSessionClaims, PassScope, UpdateGuestPassRequest};
use std::collections::BTreeSet;
use tokio::sync::broadcast;

fn map_pass_claims(lobby_id: String, claims: GuestPassSessionClaims) -> GuestSessionClaims {
    GuestSessionClaims {
        lobby_id,
        participant_id: claims.subject_id,
        username: claims.display_name,
        is_admin: claims.is_admin,
        expires_ms: claims.expires_ms,
    }
}

impl PartyManager {
    pub fn create_lobby(&self, req: CreateLobbyRequest) -> Result<LobbySummary, String> {
        let title = req.title.trim();
        if title.is_empty() {
            return Err("lobby title is required".into());
        }
        let mut g = self.inner.write().expect("party lock");
        let cfg = g.state.config.clone();
        let auto_approve_bytes = req
            .auto_approve_bytes
            .unwrap_or(cfg.default_auto_approve_bytes)
            .max(1024 * 1024);
        let max_file_bytes = req
            .max_file_bytes
            .unwrap_or(cfg.default_max_file_bytes)
            .max(auto_approve_bytes);
        let default_base = cfg
            .default_storage_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("party-media").to_string_lossy().to_string());
        let storage_dir = req
            .storage_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&default_base)
            .to_string();

        let id = format!("party-{}", random_hex(5));
        let lobby = PersistedLobby {
            id: id.clone(),
            title: title.chars().take(120).collect(),
            invite_secret: String::new(),
            pin_hash: None,
            locked: false,
            closed: false,
            allow_member_uploads: req.allow_member_uploads,
            invited_uploaders: BTreeSet::new(),
            auto_approve_bytes,
            max_file_bytes,
            keep_media: req.keep_media.unwrap_or(cfg.default_keep_media),
            storage_dir,
            created_at_ms: now_unix_ms(),
            media_queue: Vec::new(),
            playback: PlaybackState::default(),
        };
        std::fs::create_dir_all(self.lobby_storage_dir(&lobby))
            .map_err(|e| format!("failed to create party media dir: {e}"))?;

        g.state.lobbies.insert(id.clone(), lobby.clone());
        g.runtimes.insert(id.clone(), LobbyRuntime::default());
        let (tx, _) = broadcast::channel(256);
        g.channels.insert(id.clone(), tx);
        self.save_state(&g.state);
        drop(g);
        let _ = self.passes.ensure_linked_pass(
            PassScope::WatchParty { lobby_id: id.clone() },
            format!("Watch Party: {}", lobby.title),
            None,
            req.pin.as_deref(),
        );
        self.list_lobbies()
            .into_iter()
            .find(|l| l.id == id)
            .ok_or_else(|| "created lobby missing".into())
    }

    pub fn update_lobby(&self, lobby_id: &str, req: UpdateLobbyRequest) -> Result<LobbySnapshot, String> {
        let mut g = self.inner.write().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get_mut(lobby_id)
            .ok_or_else(|| format!("lobby '{lobby_id}' not found"))?;
        let mut pass_update = UpdateGuestPassRequest::default();
        let mut touch_pass = false;
        if let Some(t) = req.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lobby.title = t.chars().take(120).collect();
            pass_update.label = Some(format!("Watch Party: {}", lobby.title));
            touch_pass = true;
        }
        if req.clear_pin.unwrap_or(false) {
            lobby.pin_hash = None;
            pass_update.clear_pin = Some(true);
            touch_pass = true;
        } else if let Some(p) = req.pin.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lobby.pin_hash = None;
            pass_update.pin = Some(p.to_string());
            touch_pass = true;
        }
        if let Some(locked) = req.locked {
            lobby.locked = locked;
        }
        if let Some(allow) = req.allow_member_uploads {
            lobby.allow_member_uploads = allow;
        }
        if let Some(auto_b) = req.auto_approve_bytes {
            lobby.auto_approve_bytes = auto_b.max(1024 * 1024);
            lobby.max_file_bytes = lobby.max_file_bytes.max(lobby.auto_approve_bytes);
        }
        if let Some(max_b) = req.max_file_bytes {
            lobby.max_file_bytes = max_b.max(lobby.auto_approve_bytes);
        }
        if let Some(keep) = req.keep_media {
            lobby.keep_media = keep;
        }
        let regen = req.regenerate_invite.unwrap_or(false);
        let lobby_title = lobby.title.clone();
        self.save_state(&g.state);
        drop(g);

        if touch_pass || regen {
            let pass = self.passes.ensure_linked_pass(
                PassScope::WatchParty { lobby_id: lobby_id.to_string() },
                format!("Watch Party: {lobby_title}"),
                None,
                None,
            );
            if touch_pass {
                let _ = self.passes.update(&pass.id, pass_update);
            }
            if regen {
                let _ = self.passes.rotate_secret(&pass.id);
            }
        }
        let g = self.inner.read().expect("party lock");
        self.broadcast_state(&g, lobby_id);
        let (_, has_pin) = self.lobby_pass_meta(lobby_id);
        let lobby = &g.state.lobbies[lobby_id];
        let rt = &g.runtimes[lobby_id];
        Ok(Self::build_snapshot(lobby, rt, has_pin))
    }

    pub fn close_and_delete_lobby(&self, lobby_id: &str, purge_media: bool) -> Result<(), String> {
        let mut g = self.inner.write().expect("party lock");
        let Some(lobby) = g.state.lobbies.remove(lobby_id) else {
            return Err(format!("lobby '{lobby_id}' not found"));
        };
        let storage_dir = self.lobby_storage_dir(&lobby);
        let should_delete = purge_media || !lobby.keep_media;
        if let Some(tx) = g.channels.remove(lobby_id) {
            let _ = tx.send(ServerWsMsg::Closed {
                reason: "Lobby closed by host".into(),
            });
        }
        g.runtimes.remove(lobby_id);
        self.save_state(&g.state);
        drop(g);
        self.passes
            .delete_by_scope(|s| matches!(s, PassScope::WatchParty { lobby_id: lid } if lid == lobby_id));
        if should_delete && storage_dir.exists() {
            let _ = std::fs::remove_dir_all(&storage_dir);
        }
        Ok(())
    }

    pub fn get_guest_info(&self, lobby_id: &str, invite: &str) -> Result<serde_json::Value, String> {
        let pass = self
            .passes
            .verify_secret_for_scope(invite, |s| matches!(s, PassScope::WatchParty { lobby_id: lid } if lid == lobby_id))?;
        let g = self.inner.read().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| "Lobby not found".to_string())?;
        if lobby.closed {
            return Err("This lobby has ended".into());
        }
        let connected = g
            .runtimes
            .get(lobby_id)
            .map(|r| r.participants.values().filter(|p| p.connected).count())
            .unwrap_or(0);
        Ok(serde_json::json!({
            "id": lobby.id,
            "title": lobby.title,
            "requires_pin": pass.has_pin,
            "locked": lobby.locked,
            "participant_count": connected,
            "media_count": lobby.media_queue.len(),
        }))
    }

    pub fn get_admin_snapshot(&self, lobby_id: &str) -> Result<LobbySnapshot, String> {
        let (_, has_pin) = self.lobby_pass_meta(lobby_id);
        let g = self.inner.read().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| format!("lobby '{lobby_id}' not found"))?;
        let rt = g
            .runtimes
            .get(lobby_id)
            .ok_or_else(|| format!("lobby '{lobby_id}' runtime missing"))?;
        Ok(Self::build_snapshot(lobby, rt, has_pin))
    }

    /// Joins an unauthenticated guest into `lobby_id` if their Guest Pass (+ optional PIN) validates,
    /// returning a Vault-sealed `session_token` strictly scoped to this lobby.
    pub fn join_guest(
        &self,
        lobby_id: &str,
        invite: &str,
        username: &str,
        pin: Option<&str>,
    ) -> Result<(String, GuestSessionClaims), String> {
        let clean_name: String = username.trim().chars().take(40).collect();
        if clean_name.is_empty() {
            return Err("Please enter a display username".into());
        }
        let (allow_member_uploads, locked, closed) = {
            let g = self.inner.read().expect("party lock");
            let lobby = g
                .state
                .lobbies
                .get(lobby_id)
                .ok_or_else(|| "Lobby not found".to_string())?;
            (lobby.allow_member_uploads, lobby.locked, lobby.closed)
        };
        if closed {
            return Err("This lobby has closed".into());
        }
        if locked {
            return Err("This lobby is currently locked by the host".into());
        }
        let pass = self
            .passes
            .find_by_scope(|s| matches!(s, PassScope::WatchParty { lobby_id: lid } if lid == lobby_id))
            .ok_or_else(|| "Invite link is not valid for this lobby".to_string())?;
        let participant_id = format!("g-{}", random_hex(6));
        let (token, pass_claims) = self.passes.redeem(
            &pass.id,
            invite,
            pin,
            participant_id.clone(),
            clean_name.clone(),
        )?;
        let claims = map_pass_claims(lobby_id.to_string(), pass_claims);

        let now = now_unix_ms();
        let mut g = self.inner.write().expect("party lock");
        let rt = g.runtimes.entry(lobby_id.to_string()).or_default();
        rt.participants.insert(
            participant_id.clone(),
            ParticipantView {
                id: participant_id,
                username: clean_name,
                is_admin: false,
                connected: false,
                rtt_ms: 0.0,
                clock_offset_ms: 0.0,
                position_secs: 0.0,
                buffering: false,
                ready_state: 0,
                can_upload: allow_member_uploads,
                upload_prompted: false,
                kicked: false,
                joined_at_ms: now,
                last_seen_ms: now,
            },
        );
        self.broadcast_state(&g, lobby_id);
        Ok((token, claims))
    }

    /// Registers or refreshes the Klyro admin inside `lobby_id` and mints an admin lobby session token.
    pub fn issue_admin_session(&self, lobby_id: &str, username: &str) -> Result<(String, GuestSessionClaims), String> {
        let mut g = self.inner.write().expect("party lock");
        if !g.state.lobbies.contains_key(lobby_id) {
            return Err(format!("lobby '{lobby_id}' not found"));
        }
        let now = now_unix_ms();
        let rt = g.runtimes.entry(lobby_id.to_string()).or_default();
        let participant_id = rt
            .participants
            .values()
            .find(|p| p.is_admin)
            .map(|p| p.id.clone())
            .unwrap_or_else(|| format!("host-{}", random_hex(4)));
        let clean = if username.trim().is_empty() {
            "Host".to_string()
        } else {
            username.trim().chars().take(40).collect()
        };
        rt.participants
            .entry(participant_id.clone())
            .and_modify(|p| p.username = clean.clone())
            .or_insert_with(|| ParticipantView {
                id: participant_id.clone(),
                username: clean.clone(),
                is_admin: true,
                connected: false,
                rtt_ms: 0.0,
                clock_offset_ms: 0.0,
                position_secs: 0.0,
                buffering: false,
                ready_state: 0,
                can_upload: true,
                upload_prompted: false,
                kicked: false,
                joined_at_ms: now,
                last_seen_ms: now,
            });
        drop(g);
        let (token, pass_claims) = self.passes.issue_system_session(
            None,
            PassScope::WatchParty { lobby_id: lobby_id.to_string() },
            participant_id,
            clean,
            true,
            None,
        )?;
        Ok((token, map_pass_claims(lobby_id.to_string(), pass_claims)))
    }

    /// Issues a deterministic, read-only viewer session for the Dual-Mode Wallboard / TV Receiver.
    pub fn issue_tv_receiver_session(&self, lobby_id: &str) -> Result<(String, GuestSessionClaims), String> {
        let mut g = self.inner.write().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| format!("lobby '{lobby_id}' not found"))?;
        if lobby.closed {
            return Err("lobby has closed".into());
        }
        let now = now_unix_ms();
        let rt = g.runtimes.entry(lobby_id.to_string()).or_default();
        let participant_id = "tv-wallboard".to_string();
        let clean = "Living Room TV".to_string();
        rt.participants
            .entry(participant_id.clone())
            .and_modify(|p| {
                p.username = clean.clone();
                p.last_seen_ms = now;
            })
            .or_insert_with(|| ParticipantView {
                id: participant_id.clone(),
                username: clean.clone(),
                is_admin: false,
                connected: false,
                rtt_ms: 0.0,
                clock_offset_ms: 0.0,
                position_secs: 0.0,
                buffering: false,
                ready_state: 0,
                can_upload: false,
                upload_prompted: false,
                kicked: false,
                joined_at_ms: now,
                last_seen_ms: now,
            });
        drop(g);
        let (token, pass_claims) = self.passes.issue_system_session(
            None,
            PassScope::WatchParty { lobby_id: lobby_id.to_string() },
            participant_id,
            clean,
            false,
            None,
        )?;
        Ok((token, map_pass_claims(lobby_id.to_string(), pass_claims)))
    }

    pub fn verify_session(&self, lobby_id: &str, token: &str) -> Result<GuestSessionClaims, String> {
        let pass_claims = self.passes.verify_session(
            token,
            |s| matches!(s, PassScope::WatchParty { lobby_id: lid } if lid == lobby_id),
        )?;
        let claims = map_pass_claims(lobby_id.to_string(), pass_claims);
        let g = self.inner.read().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| "lobby no longer exists".to_string())?;
        if lobby.closed {
            return Err("lobby has closed".into());
        }
        if let Some(p) = g
            .runtimes
            .get(lobby_id)
            .and_then(|r| r.participants.get(&claims.participant_id))
            && p.kicked
        {
            return Err("you were removed from this lobby".into());
        }
        Ok(claims)
    }

    pub fn subscribe_ws(
        &self,
        claims: &GuestSessionClaims,
    ) -> Result<(broadcast::Receiver<ServerWsMsg>, LobbySnapshot), String> {
        let (_, has_pin) = self.lobby_pass_meta(&claims.lobby_id);
        let mut g = self.inner.write().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(&claims.lobby_id)
            .ok_or_else(|| "lobby not found".to_string())?
            .clone();
        let now = now_unix_ms();
        let rx = g
            .channels
            .get(&claims.lobby_id)
            .ok_or_else(|| "lobby channel missing".to_string())?
            .subscribe();
        let rt = g.runtimes.entry(claims.lobby_id.clone()).or_default();
        if let Some(existing) = rt.participants.get(&claims.participant_id)
            && existing.kicked
        {
            return Err("you were removed from this lobby".into());
        }
        *rt.conn_counts
            .entry(claims.participant_id.clone())
            .or_insert(0) += 1;
        rt.participants
            .entry(claims.participant_id.clone())
            .and_modify(|p| {
                p.connected = true;
                p.last_seen_ms = now;
            })
            .or_insert_with(|| ParticipantView {
                id: claims.participant_id.clone(),
                username: claims.username.clone(),
                is_admin: claims.is_admin,
                connected: true,
                rtt_ms: 0.0,
                clock_offset_ms: 0.0,
                position_secs: 0.0,
                buffering: false,
                ready_state: 0,
                can_upload: claims.is_admin
                    || lobby.allow_member_uploads
                    || lobby.invited_uploaders.contains(&claims.participant_id),
                upload_prompted: false,
                kicked: false,
                joined_at_ms: now,
                last_seen_ms: now,
            });
        let snap = Self::build_snapshot(&lobby, rt, has_pin);
        self.broadcast_state(&g, &claims.lobby_id);
        Ok((rx, snap))
    }

    pub fn disconnect_ws(&self, claims: &GuestSessionClaims) {
        let mut g = self.inner.write().expect("party lock");
        if let Some(rt) = g.runtimes.get_mut(&claims.lobby_id) {
            if let Some(cnt) = rt.conn_counts.get_mut(&claims.participant_id) {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0
                    && let Some(p) = rt.participants.get_mut(&claims.participant_id)
                {
                    p.connected = false;
                }
            }
            self.broadcast_state(&g, &claims.lobby_id);
        }
    }
}
