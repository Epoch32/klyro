use super::PartyManager;
use super::media::{available_disk_bytes, mime_for_media_filename, probe_and_prepare_media};
use super::protocol::{
    PartyMediaItem, UPLOAD_TOKEN_AAD, UPLOAD_TOKEN_TTL_MS, UploadTokenClaims, random_hex,
    seal_token, unseal_token,
};
use klyro_host_ops::now_unix_ms;
use axum::http::StatusCode;
use std::path::{Path, PathBuf};

pub struct UploadStreamTarget {
    pub tmp_path: PathBuf,
    pub lobby_dir: PathBuf,
    pub approved_bytes: u64,
    pub resume_offset: u64,
    pub filename: String,
    pub participant_id: String,
    pub username: String,
}

impl PartyManager {
    pub(super) fn mint_upload_token(
        &self,
        lobby_id: &str,
        participant_id: &str,
        username: &str,
        filename: String,
        approved_bytes: u64,
    ) -> Result<(String, String, String, u64), String> {
        let upload_id = format!("up-{}", random_hex(8));
        let now = now_unix_ms();
        let expires_ms = now.saturating_add(UPLOAD_TOKEN_TTL_MS);
        let claims = UploadTokenClaims {
            upload_id: upload_id.clone(),
            lobby_id: lobby_id.to_string(),
            participant_id: participant_id.to_string(),
            filename: filename.clone(),
            approved_bytes,
            expires_ms,
        };
        let token = seal_token(&self.vault, UPLOAD_TOKEN_AAD, &claims)?;
        let url = format!("/v1/party/{lobby_id}/upload/{upload_id}/ws");
        let mut g = self.inner.write().expect("party lock");
        let rt = g.runtimes.entry(lobby_id.to_string()).or_default();
        rt.active_tokens.insert(
            upload_id.clone(),
            super::UploadTokenEntry {
                lobby_id: lobby_id.to_string(),
                participant_id: participant_id.to_string(),
                username: username.to_string(),
                filename,
                approved_bytes,
                expires_ms,
                active: false,
                received_bytes: 0,
                completed_ranges: Vec::new(),
                parallel_file: None,
                last_progress_ms: 0,
            },
        );
        Ok((upload_id, token, url, approved_bytes))
    }

    pub(super) fn validate_disk_and_size(&self, dir: &Path, size_bytes: u64, max_bytes: u64) -> Result<(), String> {
        if size_bytes == 0 {
            return Err("File is empty (0 bytes)".into());
        }
        if size_bytes > max_bytes {
            let max_gb = max_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            return Err(format!("File exceeds maximum allowed lobby limit ({max_gb:.2} GiB)"));
        }
        let headroom = (size_bytes / 20).min(256 * 1024 * 1024);
        let avail = available_disk_bytes(dir)?;
        if avail < size_bytes.saturating_add(headroom) {
            let avail_gb = avail as f64 / (1024.0 * 1024.0 * 1024.0);
            return Err(format!(
                "Insufficient storage space on host ({avail_gb:.2} GiB available)"
            ));
        }
        Ok(())
    }


    /// Validates & acquires exclusive access to an upload token, returning `resume_offset`
    /// from any partial `.part` file on disk so dropped multi-GB uploads resume seamlessly.
    pub fn acquire_upload_stream(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
        declared_content_len: Option<u64>,
    ) -> Result<UploadStreamTarget, (StatusCode, String)> {
        let claims: UploadTokenClaims = unseal_token(&self.vault, UPLOAD_TOKEN_AAD, token)
            .map_err(|e| (StatusCode::FORBIDDEN, e))?;
        if claims.lobby_id != lobby_id || claims.upload_id != upload_id {
            return Err((
                StatusCode::FORBIDDEN,
                "Upload token does not match this lobby/upload target".into(),
            ));
        }
        if now_unix_ms() > claims.expires_ms {
            return Err((StatusCode::FORBIDDEN, "Upload token expired".into()));
        }
        if let Some(len) = declared_content_len {
            if len == 0 {
                return Err((StatusCode::BAD_REQUEST, "Empty upload body".into()));
            }
            if len > claims.approved_bytes {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Content-Length exceeds approved upload limit".into(),
                ));
            }
        }

        let mut g = self.inner.write().expect("party lock");
        let lobby_dir = g
            .state
            .lobbies
            .get(lobby_id)
            .map(|l| self.lobby_storage_dir(l))
            .ok_or((StatusCode::NOT_FOUND, "Lobby not found".to_string()))?;
        let rt = g
            .runtimes
            .get_mut(lobby_id)
            .ok_or((StatusCode::NOT_FOUND, "Lobby runtime missing".to_string()))?;
        let entry = rt
            .active_tokens
            .get_mut(upload_id)
            .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
        if entry.active {
            return Err((
                StatusCode::CONFLICT,
                "Upload stream is already active".into(),
            ));
        }
        if entry.lobby_id != lobby_id || entry.participant_id != claims.participant_id {
            return Err((StatusCode::FORBIDDEN, "Upload token scope mismatch".into()));
        }

        let tmp_path = lobby_dir.join(format!("{upload_id}.part"));
        let mut resume_offset = std::fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
        if resume_offset > claims.approved_bytes {
            let _ = std::fs::remove_file(&tmp_path);
            resume_offset = 0;
        }
        entry.active = true;
        entry.received_bytes = resume_offset;

        let out = UploadStreamTarget {
            tmp_path,
            lobby_dir,
            approved_bytes: claims.approved_bytes,
            resume_offset,
            filename: claims.filename,
            participant_id: entry.participant_id.clone(),
            username: entry.username.clone(),
        };
        self.broadcast_state(&g, lobby_id);
        Ok(out)
    }

    /// Releases the active upload stream lock without deleting `.part` so a transient drop can resume.
    pub fn release_upload_stream(&self, lobby_id: &str, upload_id: &str, received_bytes: u64) {
        let mut g = self.inner.write().expect("party lock");
        if let Some(rt) = g.runtimes.get_mut(lobby_id)
            && let Some(entry) = rt.active_tokens.get_mut(upload_id)
        {
            entry.active = false;
            entry.received_bytes = received_bytes;
            self.broadcast_state(&g, lobby_id);
        }
    }

    pub fn update_upload_progress(&self, lobby_id: &str, upload_id: &str, received_bytes: u64) {
        let mut g = self.inner.write().expect("party lock");
        if let Some(rt) = g.runtimes.get_mut(lobby_id)
            && let Some(entry) = rt.active_tokens.get_mut(upload_id)
        {
            entry.received_bytes = received_bytes;
            self.broadcast_state(&g, lobby_id);
        }
    }

    pub fn abort_upload(&self, lobby_id: &str, upload_id: &str, temp_path: &Path) {
        let _ = std::fs::remove_file(temp_path);
        let _ = std::fs::remove_file(temp_path.with_extension("ranges"));
        let mut g = self.inner.write().expect("party lock");
        if let Some(rt) = g.runtimes.get_mut(lobby_id) {
            rt.active_tokens.remove(upload_id);
            self.broadcast_state(&g, lobby_id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finalize_upload(
        &self,
        lobby_id: &str,
        upload_id: &str,
        temp_path: &Path,
        lobby_dir: &Path,
        filename: &str,
        bytes_written: u64,
        participant_id: String,
        username: String,
    ) -> Result<PartyMediaItem, String> {
        let media_id = format!("med-{}", random_hex(6));
        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_else(|| "mp4".into());
        let original_file = format!("{media_id}.{ext}");
        let dest = lobby_dir.join(&original_file);
        std::fs::rename(temp_path, &dest).map_err(|e| format!("failed to finalize upload: {e}"))?;

        let title = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename)
            .to_string();
        let item = PartyMediaItem {
            id: media_id.clone(),
            title,
            filename: filename.to_string(),
            size_bytes: bytes_written,
            uploaded_by: username,
            uploaded_by_id: participant_id,
            uploaded_at_ms: now_unix_ms(),
            stream_mime: mime_for_media_filename(&original_file).into(),
            stream_file: original_file.clone(),
            original_file,
            status: "probing".into(),
            status_note: "Analyzing media codecs & resolution...".into(),
            prepare_pct: 5,
            duration_secs: 0.0,
            video_codec: String::new(),
            audio_codec: String::new(),
            resolution: Default::default(),
            subtitles: Vec::new(),
        };

        {
            let mut g = self.inner.write().expect("party lock");
            if let Some(rt) = g.runtimes.get_mut(lobby_id) {
                rt.active_tokens.remove(upload_id);
                rt.participants
                    .entry(item.uploaded_by_id.clone())
                    .and_modify(|p| p.upload_prompted = false);
            }
            if let Some(lobby) = g.state.lobbies.get_mut(lobby_id) {
                lobby.media_queue.push(item.clone());
                if lobby.playback.media_id.is_none() {
                    lobby.playback.media_id = Some(item.id.clone());
                    lobby.playback.paused = true;
                    lobby.playback.base_position_secs = 0.0;
                    lobby.playback.seq = lobby.playback.seq.saturating_add(1);
                }
            }
            self.save_state(&g.state);
            self.broadcast_state(&g, lobby_id);
        }

        let mgr = self.clone();
        let lid = lobby_id.to_string();
        let ldir = lobby_dir.to_path_buf();
        let probe_item = item.clone();
        tokio::spawn(async move {
            probe_and_prepare_media(ldir, probe_item, move |updated| {
                let mut g = mgr.inner.write().expect("party lock");
                if let Some(lobby) = g.state.lobbies.get_mut(&lid)
                    && let Some(slot) = lobby.media_queue.iter_mut().find(|m| m.id == updated.id)
                {
                    *slot = updated.clone();
                }
                mgr.save_state(&g.state);
                mgr.broadcast_state(&g, &lid);
            })
            .await;
        });

        Ok(item)
    }

    pub fn resolve_media_file(&self, lobby_id: &str, media_id: &str) -> Result<(PathBuf, String), String> {
        let g = self.inner.read().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| "Lobby not found".to_string())?;
        let item = lobby
            .media_queue
            .iter()
            .find(|m| m.id == media_id)
            .ok_or_else(|| "Media not found".to_string())?;
        let rel = if item.stream_file.is_empty() {
            &item.original_file
        } else {
            &item.stream_file
        };
        let dir = self.lobby_storage_dir(lobby);
        let path = klyro_core::util::resolve_safe_path(
            &dir,
            rel,
            klyro_core::util::MissingPathPolicy::AllowMissingAncestors,
        )
        .map(|(p, _)| p)?;
        if !path.is_file() {
            return Err("Media file missing on disk".into());
        }
        Ok((path, item.stream_mime.clone()))
    }

    pub fn resolve_subtitle_file(
        &self,
        lobby_id: &str,
        media_id: &str,
        sub_idx: usize,
    ) -> Result<PathBuf, String> {
        let g = self.inner.read().expect("party lock");
        let lobby = g
            .state
            .lobbies
            .get(lobby_id)
            .ok_or_else(|| "Lobby not found".to_string())?;
        let item = lobby
            .media_queue
            .iter()
            .find(|m| m.id == media_id)
            .ok_or_else(|| "Media not found".to_string())?;
        let track = item
            .subtitles
            .iter()
            .find(|s| s.index == sub_idx)
            .ok_or_else(|| "Subtitle track not found".to_string())?;
        let dir = self.lobby_storage_dir(lobby);
        let (path, _) = klyro_core::util::resolve_safe_path(
            &dir,
            &track.vtt_file,
            klyro_core::util::MissingPathPolicy::AllowMissingAncestors,
        )?;
        Ok(path)
    }
}


#[cfg(test)]
mod tests {
    use super::super::protocol::{ClientWsMsg, ServerWsMsg};
    use super::super::*;
    use klyro_vault::MasterKey;
    use std::sync::Arc;

    #[test]
    fn guest_lobby_scope_and_upload_token_validation_works() {
        let dir = std::env::temp_dir().join(format!("klyro_party_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let passes = klyro_auth::GuestPassManager::open(&dir, vault.clone());
        let mgr = PartyManager::open(&dir, vault, passes);

        let l1 = mgr
            .create_lobby(CreateLobbyRequest {
                title: "Friday Movie".into(),
                pin: Some("1234".into()),
                allow_member_uploads: false,
                auto_approve_bytes: Some(2 * 1024 * 1024),
                max_file_bytes: Some(20 * 1024 * 1024),
                keep_media: Some(false),
                storage_dir: None,
            })
            .unwrap();
        let l2 = mgr
            .create_lobby(CreateLobbyRequest {
                title: "Other Room".into(),
                pin: None,
                allow_member_uploads: false,
                auto_approve_bytes: None,
                max_file_bytes: None,
                keep_media: None,
                storage_dir: None,
            })
            .unwrap();

        // Wrong invite or wrong PIN must fail
        assert!(mgr.join_guest(&l1.id, "wrong", "Alice", Some("1234")).is_err());
        assert!(mgr.join_guest(&l1.id, &l1.invite_secret, "Alice", Some("9999")).is_err());

        // Valid join mints token strictly scoped to l1
        let (tok, claims) = mgr
            .join_guest(&l1.id, &l1.invite_secret, "Alice", Some("1234"))
            .unwrap();
        assert!(mgr.verify_session(&l1.id, &tok).is_ok());
        assert!(mgr.verify_session(&l2.id, &tok).is_err());

        // Unpermitted guest cannot obtain an upload token
        let (mut rx, _) = mgr.subscribe_ws(&claims).unwrap();
        mgr.handle_client_msg(
            &claims,
            ClientWsMsg::UploadRequest {
                request_id: "r1".into(),
                filename: "movie.mkv".into(),
                size_bytes: 1024,
                mime: "video/x-matroska".into(),
            },
        );
        // Drain State broadcast, then inspect UploadRejected
        let mut saw_rejected = false;
        while let Ok(ev) = rx.try_recv() {
            if let ServerWsMsg::UploadRejected { .. } = ev {
                saw_rejected = true;
            }
        }
        assert!(saw_rejected);

        // Grant upload to Alice and request an oversized 5 MiB file (> 2 MiB auto threshold)
        let (_htok, host_claims) = mgr.issue_admin_session(&l1.id, "Admin").unwrap();
        mgr.handle_client_msg(
            &host_claims,
            ClientWsMsg::GrantUpload {
                participant_id: claims.participant_id.clone(),
                allow: true,
                prompt: true,
            },
        );
        mgr.handle_client_msg(
            &claims,
            ClientWsMsg::UploadRequest {
                request_id: "r2".into(),
                filename: "big.mkv".into(),
                size_bytes: 5 * 1024 * 1024,
                mime: "video/x-matroska".into(),
            },
        );
        assert_eq!(mgr.get_admin_snapshot(&l1.id).unwrap().pending_approvals.len(), 1);

        // Admin approves -> single-use upload token issued & cannot be replayed
        mgr.handle_client_msg(
            &host_claims,
            ClientWsMsg::ApproveUpload {
                request_id: "r2".into(),
                approve: true,
            },
        );
        let mut issued = None;
        while let Ok(ev) = rx.try_recv() {
            if let ServerWsMsg::UploadAuthorized {
                upload_id,
                upload_token,
                ..
            } = ev
            {
                issued = Some((upload_id, upload_token));
            }
        }
        let (up_id, up_tok) = issued.expect("upload token should be issued after approval");
        // Oversized Content-Length spoof must fail
        assert!(mgr.acquire_upload_stream(&l1.id, &up_id, &up_tok, Some(10 * 1024 * 1024)).is_err());
        // Acquire exclusive stream, write partial bytes, release, and resume cleanly at offset
        let t0 = mgr
            .acquire_upload_stream(&l1.id, &up_id, &up_tok, Some(5 * 1024 * 1024))
            .unwrap();
        assert_eq!(t0.resume_offset, 0);
        // Concurrent duplicate acquire while active must fail
        assert!(mgr.acquire_upload_stream(&l1.id, &up_id, &up_tok, Some(5 * 1024 * 1024)).is_err());
        std::fs::write(&t0.tmp_path, vec![1u8; 512]).unwrap();
        mgr.release_upload_stream(&l1.id, &up_id, 512);
        let t1 = mgr
            .acquire_upload_stream(&l1.id, &up_id, &up_tok, Some(5 * 1024 * 1024))
            .unwrap();
        assert_eq!(t1.resume_offset, 512);
        // Explicit abort consumes token & cleans partial file
        mgr.abort_upload(&l1.id, &up_id, &t0.tmp_path);
        assert!(mgr.acquire_upload_stream(&l1.id, &up_id, &up_tok, Some(5 * 1024 * 1024)).is_err());

        mgr.close_and_delete_lobby(&l1.id, true).unwrap();
        mgr.close_and_delete_lobby(&l2.id, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
