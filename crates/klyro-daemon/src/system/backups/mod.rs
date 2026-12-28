pub mod engine;
pub mod restic;

use crate::system::now_unix_ms;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

fn default_chunked_engine() -> String {
    "chunked".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecord {
    pub id: String,
    pub workload_id: String,
    pub workload_kind: String,
    pub route_id: String,
    pub bucket: String,
    pub object_prefix: String,
    pub chunk_count: u32,
    pub uncompressed_bytes: u64,
    pub stored_bytes: u64,
    pub encrypted: bool,
    pub created_at_ms: u64,
    pub status: String, // "completed" | "failed"
    pub note: String,
    #[serde(default = "default_chunked_engine")]
    pub engine: String, // "restic" | "chunked"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSchedule {
    pub id: String,
    pub workload_id: String, // "*" for all workloads, or specific workload ID
    pub route_id: String,
    pub interval_hours: u32,
    pub keep_last: usize,
    pub enabled: bool,
    pub last_run_ms: Option<u64>,
    pub next_run_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupsStateFile {
    pub backups: Vec<BackupRecord>,
    pub schedules: Vec<BackupSchedule>,
}

#[derive(Clone)]
pub struct BackupManager {
    file_path: PathBuf,
    state: Arc<RwLock<BackupsStateFile>>,
}

impl BackupManager {
    pub fn new(data_dir: &Path) -> Self {
        let file_path = data_dir.join("backups.json");
        let loaded = fs::read_to_string(&file_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<BackupsStateFile>(&raw).ok())
            .unwrap_or_default();
        Self {
            file_path,
            state: Arc::new(RwLock::new(loaded)),
        }
    }

    pub fn list(&self, workload_id: Option<&str>) -> BackupsStateFile {
        let g = self.state.read().expect("backups read");
        let mut backups: Vec<BackupRecord> = g
            .backups
            .iter()
            .filter(|b| workload_id.is_none_or(|wid| b.workload_id == wid))
            .cloned()
            .collect();
        backups.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));

        let schedules: Vec<BackupSchedule> = g
            .schedules
            .iter()
            .filter(|s| workload_id.is_none_or(|wid| s.workload_id == "*" || s.workload_id == wid))
            .cloned()
            .collect();
        BackupsStateFile { backups, schedules }
    }

    pub fn get_backup(&self, id: &str) -> Option<BackupRecord> {
        self.state
            .read()
            .expect("backups read")
            .backups
            .iter()
            .find(|b| b.id == id)
            .cloned()
    }

    pub fn record_backup(&self, rec: BackupRecord) {
        let mut g = self.state.write().expect("backups write");
        g.backups.retain(|b| b.id != rec.id);
        g.backups.push(rec);
        self.flush_locked(&g);
    }

    pub fn remove_backup_record(&self, id: &str) -> Option<BackupRecord> {
        let mut g = self.state.write().expect("backups write");
        let pos = g.backups.iter().position(|b| b.id == id)?;
        let removed = g.backups.remove(pos);
        self.flush_locked(&g);
        Some(removed)
    }

    pub fn upsert_schedule(
        &self,
        workload_id: String,
        route_id: String,
        interval_hours: u32,
        keep_last: usize,
        enabled: bool,
    ) -> Result<BackupSchedule, String> {
        if workload_id.trim().is_empty() || route_id.trim().is_empty() {
            return Err("workload_id and route_id are required".into());
        }
        let hours = interval_hours.clamp(1, 720);
        let keep = keep_last.clamp(1, 90);
        let now = now_unix_ms();
        let sched = BackupSchedule {
            id: format!("sched-{now}"),
            workload_id: workload_id.trim().to_string(),
            route_id: route_id.trim().to_string(),
            interval_hours: hours,
            keep_last: keep,
            enabled,
            last_run_ms: None,
            next_run_ms: now + u64::from(hours) * 3_600_000,
        };
        let mut g = self.state.write().expect("backups write");
        g.schedules.push(sched.clone());
        self.flush_locked(&g);
        Ok(sched)
    }

    pub fn delete_schedule(&self, id: &str) -> bool {
        let mut g = self.state.write().expect("backups write");
        let before = g.schedules.len();
        g.schedules.retain(|s| s.id != id);
        let changed = g.schedules.len() != before;
        if changed {
            self.flush_locked(&g);
        }
        changed
    }

    pub fn due_schedules(&self, now_ms: u64) -> Vec<BackupSchedule> {
        let mut g = self.state.write().expect("backups write");
        let mut due = Vec::new();
        let mut changed = false;
        for s in &mut g.schedules {
            if s.enabled && s.next_run_ms <= now_ms {
                s.last_run_ms = Some(now_ms);
                s.next_run_ms = now_ms + u64::from(s.interval_hours.max(1)) * 3_600_000;
                due.push(s.clone());
                changed = true;
            }
        }
        if changed {
            self.flush_locked(&g);
        }
        due
    }

    /// Return completed backups for `(workload_id, route_id)` exceeding `keep_last` (oldest first).
    pub fn expired_backups_for(
        &self,
        workload_id: &str,
        route_id: &str,
        keep_last: usize,
    ) -> Vec<BackupRecord> {
        let g = self.state.read().expect("backups read");
        let mut matching: Vec<BackupRecord> = g
            .backups
            .iter()
            .filter(|b| {
                b.workload_id == workload_id
                    && b.route_id == route_id
                    && b.status == "completed"
            })
            .cloned()
            .collect();
        matching.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        if matching.len() <= keep_last {
            return Vec::new();
        }
        matching.split_off(keep_last)
    }

    fn flush_locked(&self, state: &BackupsStateFile) {
        let _ = klyro_core::util::save_json_atomic(&self.file_path, state, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_records_schedules_and_computes_retention() {
        let dir = std::env::temp_dir().join(format!("klyro-bkp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mgr = BackupManager::new(&dir);

        for i in 1..=4u64 {
            mgr.record_backup(BackupRecord {
                id: format!("bkp-{i}"),
                workload_id: "vm1".into(),
                workload_kind: "vm".into(),
                route_id: "r2_backups".into(),
                bucket: "backups".into(),
                object_prefix: format!("klyro-backups/vm1/bkp-{i}/"),
                chunk_count: 1,
                uncompressed_bytes: 1024,
                stored_bytes: 512,
                encrypted: true,
                created_at_ms: i * 1000,
                status: "completed".into(),
                note: String::new(),
                engine: "chunked".into(),
                snapshot_id: None,
            });
        }

        let expired = mgr.expired_backups_for("vm1", "r2_backups", 2);
        assert_eq!(expired.len(), 2);
        assert_eq!(expired[0].id, "bkp-2");
        assert_eq!(expired[1].id, "bkp-1");

        let sched = mgr
            .upsert_schedule("vm1".into(), "r2_backups".into(), 24, 5, true)
            .unwrap();
        let reloaded = BackupManager::new(&dir);
        assert_eq!(reloaded.list(Some("vm1")).schedules.len(), 1);
        assert!(reloaded.delete_schedule(&sched.id));

        let _ = fs::remove_dir_all(&dir);
    }
}
