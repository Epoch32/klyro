use super::PartyManager;
use super::protocol::{PartyMediaItem, UPLOAD_TOKEN_AAD, UploadTokenClaims, unseal_token};
use crate::system::now_unix_ms;
use axum::http::StatusCode;
use serde::Serialize;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const DEFAULT_PARALLEL_PART_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_PARALLEL_PART_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct ParallelUploadInit {
    pub approved_bytes: u64,
    pub received_bytes: u64,
    pub completed_ranges: Vec<(u64, u64)>,
    pub part_bytes: u64,
    pub max_part_bytes: u64,
}

fn ranges_path(lobby_dir: &Path, upload_id: &str) -> PathBuf {
    lobby_dir.join(format!("{upload_id}.ranges"))
}

fn part_path(lobby_dir: &Path, upload_id: &str) -> PathBuf {
    lobby_dir.join(format!("{upload_id}.part"))
}

fn load_saved_ranges(path: &Path) -> Option<Vec<(u64, u64)>> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_ranges(path: &Path, ranges: &[(u64, u64)]) {
    if let Ok(json) = serde_json::to_string(ranges) {
        let _ = std::fs::write(path, json);
    }
}

pub(super) fn merge_range(ranges: &mut Vec<(u64, u64)>, start: u64, end: u64) -> u64 {
    if start < end {
        ranges.push((start, end));
    }
    ranges.sort_unstable_by_key(|r| (r.0, r.1));
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges.drain(..) {
        if s >= e {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    *ranges = merged;
    ranges.iter().map(|(s, e)| e - s).sum()
}

fn preallocate_file(file: &std::fs::File, target_len: u64) -> Result<(), String> {
    let cur = file.metadata().map(|m| m.len()).unwrap_or(0);
    if cur == target_len {
        return Ok(());
    }
    if target_len > 0 && target_len <= i64::MAX as u64 {
        // Preallocate contiguous extents where supported (ignores filesystems without fallocate).
        unsafe {
            libc::fallocate(file.as_raw_fd(), 0, 0, target_len as libc::off_t);
        }
    }
    file.set_len(target_len)
        .map_err(|e| format!("failed to preallocate upload file: {e}"))
}

impl PartyManager {
    pub(super) fn verify_upload_token(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
    ) -> Result<UploadTokenClaims, (StatusCode, String)> {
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
        Ok(claims)
    }

    /// Initializes or resumes a multi-stream parallel HTTP upload, pre-allocating disk space
    /// and returning any already-persisted byte ranges.
    pub fn init_parallel_upload(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
    ) -> Result<ParallelUploadInit, (StatusCode, String)> {
        let claims = self.verify_upload_token(lobby_id, upload_id, token)?;
        let (lobby_dir, existing_ranges) = {
            let g = self.inner.read().expect("party lock");
            let lobby = g
                .state
                .lobbies
                .get(lobby_id)
                .ok_or((StatusCode::NOT_FOUND, "Lobby not found".to_string()))?;
            let rt = g
                .runtimes
                .get(lobby_id)
                .ok_or((StatusCode::NOT_FOUND, "Lobby runtime missing".to_string()))?;
            let entry = rt
                .active_tokens
                .get(upload_id)
                .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
            if entry.lobby_id != lobby_id || entry.participant_id != claims.participant_id {
                return Err((StatusCode::FORBIDDEN, "Upload token scope mismatch".into()));
            }
            (self.lobby_storage_dir(lobby), entry.completed_ranges.clone())
        };

        std::fs::create_dir_all(&lobby_dir).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("create media dir failed: {e}"),
            )
        })?;
        let tmp_path = part_path(&lobby_dir, upload_id);
        let rpath = ranges_path(&lobby_dir, upload_id);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&tmp_path)
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("open upload file failed: {e}"),
                )
            })?;

        let mut merged_ranges = if !existing_ranges.is_empty() {
            existing_ranges
        } else if let Some(saved) = load_saved_ranges(&rpath) {
            saved
        } else {
            let cur_len = file.metadata().map(|m| m.len()).unwrap_or(0);
            if cur_len > 0 && cur_len < claims.approved_bytes {
                vec![(0, cur_len)]
            } else {
                Vec::new()
            }
        };
        let total = merge_range(&mut merged_ranges, 0, 0);
        preallocate_file(&file, claims.approved_bytes)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        save_ranges(&rpath, &merged_ranges);

        let shared_file = Arc::new(file);
        let mut g = self.inner.write().expect("party lock");
        let rt = g
            .runtimes
            .get_mut(lobby_id)
            .ok_or((StatusCode::NOT_FOUND, "Lobby runtime missing".to_string()))?;
        let entry = rt
            .active_tokens
            .get_mut(upload_id)
            .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
        entry.parallel_file = Some(shared_file);
        entry.completed_ranges = merged_ranges.clone();
        entry.active = true;
        entry.received_bytes = total;
        self.broadcast_state(&g, lobby_id);

        Ok(ParallelUploadInit {
            approved_bytes: claims.approved_bytes,
            received_bytes: total,
            completed_ranges: merged_ranges,
            part_bytes: DEFAULT_PARALLEL_PART_BYTES,
            max_part_bytes: MAX_PARALLEL_PART_BYTES,
        })
    }

    /// Returns the shared positional-write file handle and approved upper bound for a chunk PUT.
    pub fn parallel_part_target(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
        offset: u64,
        declared_len: Option<u64>,
    ) -> Result<(Arc<std::fs::File>, u64), (StatusCode, String)> {
        let claims = self.verify_upload_token(lobby_id, upload_id, token)?;
        if offset >= claims.approved_bytes {
            return Err((StatusCode::RANGE_NOT_SATISFIABLE, "Offset beyond approved file size".into()));
        }
        if let Some(len) = declared_len {
            if len == 0 {
                return Err((StatusCode::BAD_REQUEST, "Empty part payload".into()));
            }
            if len > MAX_PARALLEL_PART_BYTES + 1024 * 1024 {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "Part chunk too large".into()));
            }
            if offset.saturating_add(len) > claims.approved_bytes {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "Part exceeds approved size limit".into()));
            }
        }

        {
            let g = self.inner.read().expect("party lock");
            let entry = g
                .runtimes
                .get(lobby_id)
                .and_then(|rt| rt.active_tokens.get(upload_id))
                .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
            if entry.lobby_id != lobby_id || entry.participant_id != claims.participant_id {
                return Err((StatusCode::FORBIDDEN, "Upload token scope mismatch".into()));
            }
            if let Some(f) = &entry.parallel_file {
                return Ok((f.clone(), claims.approved_bytes));
            }
        }

        // Lazy fallback if a server restart or transient state dropped the cached fd handle.
        self.init_parallel_upload(lobby_id, upload_id, token)?;
        let g = self.inner.read().expect("party lock");
        let f = g
            .runtimes
            .get(lobby_id)
            .and_then(|rt| rt.active_tokens.get(upload_id))
            .and_then(|e| e.parallel_file.clone())
            .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Upload handle missing".to_string()))?;
        Ok((f, claims.approved_bytes))
    }

    /// Records a completed `[start, start + len)` part and periodically broadcasts progress.
    pub fn record_parallel_part(
        &self,
        lobby_id: &str,
        upload_id: &str,
        start: u64,
        len: u64,
    ) -> u64 {
        let mut g = self.inner.write().expect("party lock");
        let lobby_dir = g
            .state
            .lobbies
            .get(lobby_id)
            .map(|l| self.lobby_storage_dir(l));
        let Some(rt) = g.runtimes.get_mut(lobby_id) else {
            return 0;
        };
        let Some(entry) = rt.active_tokens.get_mut(upload_id) else {
            return 0;
        };
        let end = start.saturating_add(len).min(entry.approved_bytes);
        let total = merge_range(&mut entry.completed_ranges, start, end);
        entry.received_bytes = total;
        let now = now_unix_ms();
        let should_broadcast =
            total >= entry.approved_bytes || now.saturating_sub(entry.last_progress_ms) >= 300;
        if let Some(dir) = lobby_dir {
            save_ranges(&ranges_path(&dir, upload_id), &entry.completed_ranges);
        }
        if should_broadcast {
            entry.last_progress_ms = now;
            self.broadcast_state(&g, lobby_id);
        }
        total
    }

    /// Verifies every byte `[0, approved_bytes)` was written, cleans up range state, and finalizes media.
    pub fn complete_parallel_upload(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
    ) -> Result<PartyMediaItem, (StatusCode, String)> {
        let claims = self.verify_upload_token(lobby_id, upload_id, token)?;
        let (lobby_dir, tmp_path, rpath, participant_id, username, filename, approved_bytes) = {
            let mut g = self.inner.write().expect("party lock");
            let lobby = g
                .state
                .lobbies
                .get(lobby_id)
                .ok_or((StatusCode::NOT_FOUND, "Lobby not found".to_string()))?;
            let lobby_dir = self.lobby_storage_dir(lobby);
            let rt = g
                .runtimes
                .get_mut(lobby_id)
                .ok_or((StatusCode::NOT_FOUND, "Lobby runtime missing".to_string()))?;
            let entry = rt
                .active_tokens
                .get_mut(upload_id)
                .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
            if entry.lobby_id != lobby_id || entry.participant_id != claims.participant_id {
                return Err((StatusCode::FORBIDDEN, "Upload token scope mismatch".into()));
            }
            let total = merge_range(&mut entry.completed_ranges, 0, 0);
            if total != entry.approved_bytes
                || entry.completed_ranges != vec![(0, entry.approved_bytes)]
            {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "Upload incomplete ({total} of {} bytes persisted)",
                        entry.approved_bytes
                    ),
                ));
            }
            entry.parallel_file = None;
            (
                lobby_dir.clone(),
                part_path(&lobby_dir, upload_id),
                ranges_path(&lobby_dir, upload_id),
                entry.participant_id.clone(),
                entry.username.clone(),
                entry.filename.clone(),
                entry.approved_bytes,
            )
        };

        let _ = std::fs::remove_file(&rpath);
        self.finalize_upload(
            lobby_id,
            upload_id,
            &tmp_path,
            &lobby_dir,
            &filename,
            approved_bytes,
            participant_id,
            username,
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    }

    /// Cancels an active parallel upload and cleans `.part` + `.ranges` files on disk.
    pub fn abort_parallel_upload(
        &self,
        lobby_id: &str,
        upload_id: &str,
        token: &str,
    ) -> Result<(), (StatusCode, String)> {
        let claims = self.verify_upload_token(lobby_id, upload_id, token)?;
        let tmp_path = {
            let g = self.inner.read().expect("party lock");
            let lobby = g
                .state
                .lobbies
                .get(lobby_id)
                .ok_or((StatusCode::NOT_FOUND, "Lobby not found".to_string()))?;
            let entry = g
                .runtimes
                .get(lobby_id)
                .and_then(|rt| rt.active_tokens.get(upload_id))
                .ok_or((StatusCode::FORBIDDEN, "Unknown or completed upload token".to_string()))?;
            if entry.participant_id != claims.participant_id {
                return Err((StatusCode::FORBIDDEN, "Upload token scope mismatch".into()));
            }
            part_path(&self.lobby_storage_dir(lobby), upload_id)
        };
        self.abort_upload(lobby_id, upload_id, &tmp_path);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::party::CreateLobbyRequest;
    use klyro_vault::{MasterKey, Vault};
    use std::os::unix::fs::FileExt;
    use std::sync::Arc;

    #[test]
    fn merge_range_coalesces_out_of_order_and_overlapping_spans() {
        let mut ranges = Vec::new();
        assert_eq!(merge_range(&mut ranges, 100, 200), 100);
        assert_eq!(merge_range(&mut ranges, 0, 50), 150);
        assert_eq!(merge_range(&mut ranges, 50, 100), 200);
        assert_eq!(ranges, vec![(0, 200)]);
        assert_eq!(merge_range(&mut ranges, 180, 250), 250);
        assert_eq!(ranges, vec![(0, 250)]);
    }

    #[tokio::test]
    async fn parallel_upload_writes_out_of_order_and_completes() {
        let dir = std::env::temp_dir().join(format!("klyro_parallel_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let passes = klyro_auth::GuestPassManager::open(&dir, vault.clone());
        let mgr = PartyManager::open(&dir, vault, passes);
        let lobby = mgr
            .create_lobby(CreateLobbyRequest {
                title: "Parallel Test".into(),
                pin: None,
                allow_member_uploads: false,
                auto_approve_bytes: None,
                max_file_bytes: None,
                keep_media: Some(false),
                storage_dir: None,
            })
            .unwrap();

        let (up_id, up_tok, _, _) = mgr
            .mint_upload_token(&lobby.id, "p1", "Host", "sample.mp4".into(), 1024)
            .unwrap();
        let init = mgr.init_parallel_upload(&lobby.id, &up_id, &up_tok).unwrap();
        assert_eq!(init.approved_bytes, 1024);
        assert_eq!(init.received_bytes, 0);

        let (file, bound) = mgr
            .parallel_part_target(&lobby.id, &up_id, &up_tok, 512, Some(512))
            .unwrap();
        assert_eq!(bound, 1024);
        file.write_all_at(&[0xBB; 512], 512).unwrap();
        assert_eq!(mgr.record_parallel_part(&lobby.id, &up_id, 512, 512), 512);

        // Cannot complete while [0, 512) is still missing
        assert!(mgr.complete_parallel_upload(&lobby.id, &up_id, &up_tok).is_err());

        file.write_all_at(&[0xAA; 512], 0).unwrap();
        assert_eq!(mgr.record_parallel_part(&lobby.id, &up_id, 0, 512), 1024);
        drop(file);

        let item = mgr
            .complete_parallel_upload(&lobby.id, &up_id, &up_tok)
            .unwrap();
        assert_eq!(item.size_bytes, 1024);
        let (media_path, _) = mgr.resolve_media_file(&lobby.id, &item.id).unwrap();
        let persisted = std::fs::read(media_path).unwrap();
        assert_eq!(&persisted[..512], &[0xAA; 512]);
        assert_eq!(&persisted[512..], &[0xBB; 512]);

        mgr.close_and_delete_lobby(&lobby.id, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
