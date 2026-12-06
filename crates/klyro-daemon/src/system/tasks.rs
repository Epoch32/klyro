use super::now_unix_ms;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Default)]
pub struct TaskProgress {
    /// Known completion percentage (0..=100), or None when genuinely indeterminate.
    pub progress_pct: Option<u8>,
    /// Short active stage label (e.g. "Downloading", "Unpacking dnsmasq-base").
    pub stage: Option<String>,
    /// Real bytes transferred so far, when applicable.
    pub bytes_done: Option<u64>,
    /// Total expected bytes (e.g. from Content-Length), when known.
    pub bytes_total: Option<u64>,
    /// Smoothed transfer rate in bytes/sec, when applicable.
    pub speed_bps: Option<u64>,
    /// Estimated remaining seconds, when both total and speed are known.
    pub eta_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskRecord {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub target: String,
    pub status: String, // "running" | "succeeded" | "failed"
    pub progress_pct: Option<u8>,
    pub stage: Option<String>,
    pub bytes_done: Option<u64>,
    pub bytes_total: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub summary: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemEvent {
    TaskUpdated { task: Box<TaskRecord> },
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
            "klyrod",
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
            progress_pct: None,
            stage: Some("Starting…".into()),
            bytes_done: None,
            bytes_total: None,
            speed_bps: None,
            eta_secs: None,
            started_at_ms: now_unix_ms(),
            finished_at_ms: None,
            summary: "Starting…".into(),
            lines: Vec::new(),
        };
        self.push_or_update(rec);
        id
    }

    pub fn update_progress(&self, id: &str, p: TaskProgress, summary: Option<String>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                t.progress_pct = p.progress_pct.map(|v| v.min(100));
                t.stage = p.stage;
                t.bytes_done = p.bytes_done;
                t.bytes_total = p.bytes_total;
                t.speed_bps = p.speed_bps;
                t.eta_secs = p.eta_secs;
                if let Some(s) = summary {
                    t.summary = s;
                }
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated {
                task: Box::new(task),
            });
        }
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
            let _ = self.tx.send(SystemEvent::TaskUpdated {
                task: Box::new(task),
            });
        }
    }

    pub fn finish_task(&self, id: &str, ok: bool, summary: impl Into<String>) {
        let mut updated = None;
        {
            let mut guard = self.tasks.write().expect("task hub write");
            if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
                t.status = if ok { "succeeded".into() } else { "failed".into() };
                if ok {
                    t.progress_pct = Some(100);
                }
                t.stage = None;
                t.speed_bps = None;
                t.eta_secs = None;
                t.finished_at_ms = Some(now_unix_ms());
                t.summary = summary.into();
                updated = Some(t.clone());
            }
        }
        if let Some(task) = updated {
            let _ = self.tx.send(SystemEvent::TaskUpdated {
                task: Box::new(task),
            });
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
            stage: None,
            bytes_done: None,
            bytes_total: None,
            speed_bps: None,
            eta_secs: None,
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
        let _ = self.tx.send(SystemEvent::TaskUpdated {
            task: Box::new(rec),
        });
    }
}

/* -------------------------------------------------------------------------- */
/* Image & Template Library                                                   */
/* -------------------------------------------------------------------------- */

