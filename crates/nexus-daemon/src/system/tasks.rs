use super::now_unix_ms;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize)]
pub struct TaskRecord {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub target: String,
    pub status: String, // "running" | "succeeded" | "failed"
    pub progress_pct: Option<u8>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub summary: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemEvent {
    TaskUpdated { task: TaskRecord },
    StateChanged { scope: String },
    Heartbeat { ts_ms: u64 },
}

#[derive(Clone)]
pub struct TaskHub {
    seq: Arc<AtomicU64>,
    tasks: Arc<RwLock<VecDeque<TaskRecord>>>,
    tx: broadcast::Sender<SystemEvent>,
}

impl Default for TaskHub {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskHub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        let hub = Self {
            seq: Arc::new(AtomicU64::new(1)),
            tasks: Arc::new(RwLock::new(VecDeque::with_capacity(80))),
            tx,
        };
        hub.record_instant(
            "system.boot",
            "Control plane initialized",
            "nexusd",
            true,
            "Embedded Raft, Vault, SDN IPAM, and telemetry active",
        );
        hub
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SystemEvent> {
        self.tx.subscribe()
    }

    pub fn list(&self) -> Vec<TaskRecord> {
        self.tasks
            .read()
            .expect("task hub read")
            .iter()
            .cloned()
            .collect()
    }

    pub fn notify_state_changed(&self, scope: impl Into<String>) {
        let _ = self.tx.send(SystemEvent::StateChanged {
            scope: scope.into(),
        });
    }

    pub fn start_task(
        &self,
        kind: impl Into<String>,
        title: impl Into<String>,
        target: impl Into<String>,
    ) -> String {
        let id = format!("task-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let rec = TaskRecord {
            id: id.clone(),
            kind: kind.into(),
            title: title.into(),
            target: target.into(),
            status: "running".into(),
            progress_pct: Some(5),
            started_at_ms: now_unix_ms(),
            finished_at_ms: None,
            summary: "In progress…".into(),
            lines: Vec::new(),
        };
        self.push_or_update(rec);
        id
    }

    pub fn append_log(&self, id: &str, line: impl Into<String>, progress_pct: Option<u8>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                if t.lines.len() >= 120 {
                    t.lines.remove(0);
                }
                t.lines.push(line.into());
                if let Some(p) = progress_pct {
                    t.progress_pct = Some(p.min(100));
                }
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated { task });
        }
    }

    pub fn finish_task(&self, id: &str, ok: bool, summary: impl Into<String>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                t.status = if ok { "succeeded".into() } else { "failed".into() };
                t.progress_pct = Some(100);
                t.finished_at_ms = Some(now_unix_ms());
                t.summary = summary.into();
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated { task });
        }
    }

    pub fn record_instant(
        &self,
        kind: impl Into<String>,
        title: impl Into<String>,
        target: impl Into<String>,
        ok: bool,
        summary: impl Into<String>,
    ) -> String {
        let id = format!("task-{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let ts = now_unix_ms();
        let rec = TaskRecord {
            id: id.clone(),
            kind: kind.into(),
            title: title.into(),
            target: target.into(),
            status: if ok { "succeeded".into() } else { "failed".into() },
            progress_pct: Some(100),
            started_at_ms: ts,
            finished_at_ms: Some(ts),
            summary: summary.into(),
            lines: Vec::new(),
        };
        self.push_or_update(rec);
        id
    }

    fn push_or_update(&self, rec: TaskRecord) {
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(existing) = guard.iter_mut().find(|t| t.id == rec.id) {
                *existing = rec.clone();
            } else {
                guard.push_front(rec.clone());
                while guard.len() > 80 {
                    guard.pop_back();
                }
            }
        }
        let _ = self.tx.send(SystemEvent::TaskUpdated { task: rec });
    }
}

/* -------------------------------------------------------------------------- */
/* Image & Template Library                                                   */
/* -------------------------------------------------------------------------- */

