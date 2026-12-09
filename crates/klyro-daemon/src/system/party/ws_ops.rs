use super::PartyManager;
use super::media::sanitize_media_filename;
use super::protocol::{ClientWsMsg, GuestSessionClaims, PendingUploadRequest, PlaybackState, ServerWsMsg, random_hex};
use crate::system::now_unix_ms;
use std::path::PathBuf;

impl PartyManager {
    fn max_sync_lead_ms(&self, lobby_id: &str) -> u64 {
        let g = self.inner.read().expect("party lock");
        let max_one_way = g
            .runtimes
            .get(lobby_id)
            .map(|r| {
                r.participants
                    .values()
                    .filter(|p| p.connected && p.rtt_ms.is_finite() && p.rtt_ms > 0.0)
                    .map(|p| (p.rtt_ms * 0.5).ceil() as u64)
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0)
            .min(1500);
        450u64.max(max_one_way.saturating_add(300))
    }

    /// Processes a validated WebSocket message from a lobby participant or host.
    pub fn handle_client_msg(&self, claims: &GuestSessionClaims, msg: ClientWsMsg) {
        match msg {
            ClientWsMsg::Ping { .. } => {}
            ClientWsMsg::ClientTelemetry {
                rtt_ms,
                clock_offset_ms,
                position_secs,
                buffering,
                ready_state,
            } => {
                let mut g = self.inner.write().expect("party lock");
                if let Some(rt) = g.runtimes.get_mut(&claims.lobby_id)
                    && let Some(p) = rt.participants.get_mut(&claims.participant_id)
                {
                    if rtt_ms.is_finite() && (0.0..=15_000.0).contains(&rtt_ms) {
                        p.rtt_ms = (rtt_ms * 10.0).round() / 10.0;
                    }
                    if clock_offset_ms.is_finite() {
                        p.clock_offset_ms = clock_offset_ms.round();
                    }
                    if position_secs.is_finite() && position_secs >= 0.0 {
                        p.position_secs = position_secs;
                    }
                    p.buffering = buffering;
                    p.ready_state = ready_state;
                    p.last_seen_ms = now_unix_ms();
                    self.broadcast_state(&g, &claims.lobby_id);
                }
            }
            ClientWsMsg::UploadRequest {
                request_id,
                filename,
                size_bytes,
                mime,
            } => {
                self.handle_upload_request(claims, request_id, filename, size_bytes, mime);
            }
            ClientWsMsg::ApproveUpload { request_id, approve } => {
                if !claims.is_admin {
                    return;
                }
                self.handle_approve_upload(&claims.lobby_id, &request_id, approve);
            }
            ClientWsMsg::GrantUpload {
                participant_id,
                allow,
                prompt,
            } => {
                if !claims.is_admin {
                    return;
                }
                let mut g = self.inner.write().expect("party lock");
                let mut allow_all = false;
                if let Some(lobby) = g.state.lobbies.get_mut(&claims.lobby_id) {
                    if allow {
                        lobby.invited_uploaders.insert(participant_id.clone());
                    } else {
                        lobby.invited_uploaders.remove(&participant_id);
                    }
                    allow_all = lobby.allow_member_uploads;
                }
                if let Some(rt) = g.runtimes.get_mut(&claims.lobby_id)
                    && let Some(p) = rt.participants.get_mut(&participant_id)
                {
                    p.can_upload = allow || allow_all;
                    p.upload_prompted = allow && prompt;
                }
                self.save_state(&g.state);
                self.broadcast_state(&g, &claims.lobby_id);
                if allow && prompt {
                    self.emit(
                        &g,
                        &claims.lobby_id,
                        ServerWsMsg::UploadInvited {
                            target_participant_id: participant_id,
                            by: claims.username.clone(),
                        },
                    );
                }
            }
            ClientWsMsg::SetAllowAllUploads { allow } => {
                if !claims.is_admin {
                    return;
                }
                let mut g = self.inner.write().expect("party lock");
                if let Some(lobby) = g.state.lobbies.get_mut(&claims.lobby_id) {
                    lobby.allow_member_uploads = allow;
                }
                let invited = g
                    .state
                    .lobbies
                    .get(&claims.lobby_id)
                    .map(|l| l.invited_uploaders.clone())
                    .unwrap_or_default();
                if let Some(rt) = g.runtimes.get_mut(&claims.lobby_id) {
                    for p in rt.participants.values_mut() {
                        if !p.is_admin {
                            p.can_upload = allow || invited.contains(&p.id);
                        }
                    }
                }
                self.save_state(&g.state);
                self.broadcast_state(&g, &claims.lobby_id);
            }
            cmd => self.handle_playback_or_mod(claims, cmd),
        }
    }

    fn handle_upload_request(
        &self,
        claims: &GuestSessionClaims,
        request_id: String,
        raw_filename: String,
        size_bytes: u64,
        mime: String,
    ) {
        let req_id = if request_id.trim().is_empty() {
            random_hex(6)
        } else {
            request_id.chars().take(64).collect()
        };
        let clean_name = sanitize_media_filename(&raw_filename);

        let (permitted, auto_bytes, max_bytes, storage_dir) = {
            let g = self.inner.read().expect("party lock");
            let Some(lobby) = g.state.lobbies.get(&claims.lobby_id) else {
                return;
            };
            let rt = g.runtimes.get(&claims.lobby_id);
            let allowed = claims.is_admin
                || lobby.allow_member_uploads
                || lobby.invited_uploaders.contains(&claims.participant_id)
                || rt
                    .and_then(|r| r.participants.get(&claims.participant_id))
                    .is_some_and(|p| p.can_upload);
            (
                allowed,
                lobby.auto_approve_bytes,
                lobby.max_file_bytes,
                self.lobby_storage_dir(lobby),
            )
        };

        if !permitted {
            let g = self.inner.read().expect("party lock");
            self.emit(
                &g,
                &claims.lobby_id,
                ServerWsMsg::UploadRejected {
                    target_participant_id: claims.participant_id.clone(),
                    request_id: req_id,
                    reason: "Upload permission has not been granted by the host".into(),
                },
            );
            return;
        }

        if let Err(reason) = self.validate_disk_and_size(&storage_dir, size_bytes, max_bytes) {
            let g = self.inner.read().expect("party lock");
            self.emit(
                &g,
                &claims.lobby_id,
                ServerWsMsg::UploadRejected {
                    target_participant_id: claims.participant_id.clone(),
                    request_id: req_id,
                    reason,
                },
            );
            return;
        }

        if claims.is_admin || size_bytes <= auto_bytes {
            match self.mint_upload_token(
                &claims.lobby_id,
                &claims.participant_id,
                &claims.username,
                clean_name,
                size_bytes,
            ) {
                Ok((upload_id, upload_token, upload_url, approved_bytes)) => {
                    let g = self.inner.read().expect("party lock");
                    self.emit(
                        &g,
                        &claims.lobby_id,
                        ServerWsMsg::UploadAuthorized {
                            target_participant_id: claims.participant_id.clone(),
                            request_id: req_id,
                            upload_id,
                            upload_token,
                            upload_url,
                            approved_bytes,
                        },
                    );
                }
                Err(reason) => {
                    let g = self.inner.read().expect("party lock");
                    self.emit(
                        &g,
                        &claims.lobby_id,
                        ServerWsMsg::UploadRejected {
                            target_participant_id: claims.participant_id.clone(),
                            request_id: req_id,
                            reason,
                        },
                    );
                }
            }
            return;
        }

        let mut g = self.inner.write().expect("party lock");
        let rt = g.runtimes.entry(claims.lobby_id.clone()).or_default();
        if !rt.pending_approvals.iter().any(|r| r.request_id == req_id) && rt.pending_approvals.len() < 32 {
            rt.pending_approvals.push(PendingUploadRequest {
                request_id: req_id.clone(),
                participant_id: claims.participant_id.clone(),
                username: claims.username.clone(),
                filename: clean_name.clone(),
                size_bytes,
                mime,
                created_ms: now_unix_ms(),
            });
        }
        self.broadcast_state(&g, &claims.lobby_id);
        self.emit(
            &g,
            &claims.lobby_id,
            ServerWsMsg::UploadPendingApproval {
                target_participant_id: claims.participant_id.clone(),
                request_id: req_id,
                filename: clean_name,
                size_bytes,
                threshold_bytes: auto_bytes,
            },
        );
    }

    fn handle_approve_upload(&self, lobby_id: &str, request_id: &str, approve: bool) {
        let (req, max_bytes, storage_dir) = {
            let mut g = self.inner.write().expect("party lock");
            let Some(rt) = g.runtimes.get_mut(lobby_id) else {
                return;
            };
            let Some(pos) = rt.pending_approvals.iter().position(|r| r.request_id == request_id) else {
                return;
            };
            let req = rt.pending_approvals.remove(pos);
            let Some(lobby) = g.state.lobbies.get(lobby_id) else {
                return;
            };
            let max_b = lobby.max_file_bytes;
            let dir = self.lobby_storage_dir(lobby);
            self.broadcast_state(&g, lobby_id);
            (req, max_b, dir)
        };

        if !approve {
            let g = self.inner.read().expect("party lock");
            self.emit(
                &g,
                lobby_id,
                ServerWsMsg::UploadRejected {
                    target_participant_id: req.participant_id,
                    request_id: req.request_id,
                    reason: "Host declined the oversized upload request".into(),
                },
            );
            return;
        }

        if let Err(reason) = self.validate_disk_and_size(&storage_dir, req.size_bytes, max_bytes) {
            let g = self.inner.read().expect("party lock");
            self.emit(
                &g,
                lobby_id,
                ServerWsMsg::UploadRejected {
                    target_participant_id: req.participant_id,
                    request_id: req.request_id,
                    reason,
                },
            );
            return;
        }

        match self.mint_upload_token(
            lobby_id,
            &req.participant_id,
            &req.username,
            req.filename,
            req.size_bytes,
        ) {
            Ok((upload_id, upload_token, upload_url, approved_bytes)) => {
                let g = self.inner.read().expect("party lock");
                self.emit(
                    &g,
                    lobby_id,
                    ServerWsMsg::UploadAuthorized {
                        target_participant_id: req.participant_id,
                        request_id: req.request_id,
                        upload_id,
                        upload_token,
                        upload_url,
                        approved_bytes,
                    },
                );
            }
            Err(reason) => {
                let g = self.inner.read().expect("party lock");
                self.emit(
                    &g,
                    lobby_id,
                    ServerWsMsg::UploadRejected {
                        target_participant_id: req.participant_id,
                        request_id: req.request_id,
                        reason,
                    },
                );
            }
        }
    }

    fn handle_playback_or_mod(&self, claims: &GuestSessionClaims, msg: ClientWsMsg) {
        if !claims.is_admin {
            let g = self.inner.read().expect("party lock");
            self.emit(
                &g,
                &claims.lobby_id,
                ServerWsMsg::Error {
                    target_participant_id: Some(claims.participant_id.clone()),
                    message: "Only the lobby host can control playback or moderation".into(),
                },
            );
            return;
        }

        let lead_ms = self.max_sync_lead_ms(&claims.lobby_id);
        let now = now_unix_ms();
        let mut removed_files: Vec<PathBuf> = Vec::new();
        let mut kicked_target: Option<String> = None;

        {
            let mut g = self.inner.write().expect("party lock");
            let Some(lobby) = g.state.lobbies.get_mut(&claims.lobby_id) else {
                return;
            };
            let lobby_dir = PathBuf::from(&lobby.storage_dir).join(&lobby.id);
            match msg {
                ClientWsMsg::Play { position_secs } => {
                    let pos = position_secs
                        .unwrap_or_else(|| lobby.playback.position_at(now))
                        .max(0.0);
                    lobby.playback.paused = false;
                    lobby.playback.base_position_secs = pos;
                    lobby.playback.updated_server_ms = now;
                    lobby.playback.target_start_server_ms = now.saturating_add(lead_ms);
                    lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                }
                ClientWsMsg::Pause { position_secs } => {
                    let pos = position_secs
                        .unwrap_or_else(|| lobby.playback.position_at(now))
                        .max(0.0);
                    lobby.playback.paused = true;
                    lobby.playback.base_position_secs = pos;
                    lobby.playback.updated_server_ms = now;
                    lobby.playback.target_start_server_ms = now;
                    lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                }
                ClientWsMsg::Seek { position_secs } => {
                    let pos = if position_secs.is_finite() {
                        position_secs.max(0.0)
                    } else {
                        0.0
                    };
                    lobby.playback.base_position_secs = pos;
                    lobby.playback.updated_server_ms = now;
                    lobby.playback.target_start_server_ms = if lobby.playback.paused {
                        now
                    } else {
                        now.saturating_add(lead_ms)
                    };
                    lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                }
                ClientWsMsg::SetRate { rate } => {
                    let clamped = if rate.is_finite() {
                        rate.clamp(0.25, 2.5)
                    } else {
                        1.0
                    };
                    let cur = lobby.playback.position_at(now);
                    lobby.playback.base_position_secs = cur;
                    lobby.playback.rate = clamped;
                    lobby.playback.updated_server_ms = now;
                    lobby.playback.target_start_server_ms = if lobby.playback.paused {
                        now
                    } else {
                        now.saturating_add(lead_ms)
                    };
                    lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                }
                ClientWsMsg::SelectMedia { media_id } => {
                    if lobby.media_queue.iter().any(|m| m.id == media_id) {
                        lobby.playback = PlaybackState {
                            media_id: Some(media_id),
                            paused: true,
                            base_position_secs: 0.0,
                            rate: 1.0,
                            updated_server_ms: now,
                            target_start_server_ms: now,
                            seq: lobby.playback.seq.saturating_add(1),
                        };
                    }
                }
                ClientWsMsg::RemoveMedia { media_id } => {
                    if let Some(pos) = lobby.media_queue.iter().position(|m| m.id == media_id) {
                        let item = lobby.media_queue.remove(pos);
                        if !item.original_file.is_empty() {
                            removed_files.push(lobby_dir.join(&item.original_file));
                        }
                        if !item.stream_file.is_empty() && item.stream_file != item.original_file {
                            removed_files.push(lobby_dir.join(&item.stream_file));
                        }
                        for sub in &item.subtitles {
                            removed_files.push(lobby_dir.join(&sub.vtt_file));
                        }
                        if lobby.playback.media_id.as_deref() == Some(&media_id) {
                            lobby.playback.media_id =
                                lobby.media_queue.first().map(|m| m.id.clone());
                            lobby.playback.paused = true;
                            lobby.playback.base_position_secs = 0.0;
                            lobby.playback.updated_server_ms = now;
                            lobby.playback.target_start_server_ms = now;
                            lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                        }
                    }
                }
                ClientWsMsg::SetLocked { locked } => {
                    lobby.locked = locked;
                }
                ClientWsMsg::KickParticipant { participant_id } => {
                    if participant_id != claims.participant_id {
                        lobby.invited_uploaders.remove(&participant_id);
                        if let Some(rt) = g.runtimes.get_mut(&claims.lobby_id)
                            && let Some(p) = rt.participants.get_mut(&participant_id)
                        {
                            p.kicked = true;
                            p.connected = false;
                            p.can_upload = false;
                            kicked_target = Some(participant_id);
                        }
                    }
                }
                _ => {}
            }
            self.save_state(&g.state);
            self.broadcast_state(&g, &claims.lobby_id);
            if let Some(target) = kicked_target {
                self.emit(
                    &g,
                    &claims.lobby_id,
                    ServerWsMsg::Kicked {
                        target_participant_id: target,
                        reason: "Removed by host".into(),
                    },
                );
            }
        }
        for path in removed_files {
            let _ = std::fs::remove_file(path);
        }
    }
}
