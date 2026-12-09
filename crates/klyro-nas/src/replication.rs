use klyro_host_ops::{TaskHub, now_unix_ms};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static STORE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static RUNNING_JOBS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn store_lock() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK.get_or_init(|| Mutex::new(())).lock().expect("repl store lock")
}

fn running_jobs() -> &'static Mutex<HashSet<String>> {
    RUNNING_JOBS.get_or_init(|| Mutex::new(HashSet::new()))
}
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicationJob {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub schedule_interval_mins: u64,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub delete_extraneous: bool,
    #[serde(default = "klyro_core::default_true")]
    pub compress: bool,
    #[serde(default)]
    pub bwlimit_kbps: u64,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_retention")]
    pub retention_snapshots: u32,
    #[serde(default)]
    pub last_run_ms: u64,
    #[serde(default)]
    pub last_ok: Option<bool>,
    #[serde(default)]
    pub last_summary: String,
}


fn default_ssh_port() -> u16 {
    22
}

fn default_retention() -> u32 {
    7
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicationRunRecord {
    pub job_id: String,
    pub job_name: String,
    pub engine: String,
    pub started_ms: u64,
    pub finished_ms: u64,
    pub dry_run: bool,
    pub ok: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ReplicationStore {
    jobs: Vec<ReplicationJob>,
    history: Vec<ReplicationRunRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplicationOverview {
    pub rsync_installed: bool,
    pub rclone_installed: bool,
    pub zfs_installed: bool,
    pub jobs: Vec<ReplicationJob>,
    pub history: Vec<ReplicationRunRecord>,
}

pub fn validate_job_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("job id must be 1-40 chars of [a-zA-Z0-9_-]".into());
    }
    Ok(s.to_string())
}

pub fn validate_endpoint(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 260
        || s.contains('\n')
        || s.contains('\r')
        || s.contains(';')
        || s.contains('|')
        || s.contains('&')
        || s.contains('`')
        || s.contains('$')
    {
        return Err(format!("unsafe characters in endpoint '{s}'"));
    }
    Ok(s.to_string())
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("nas_replication.json")
}

fn load_store(data_dir: &Path) -> ReplicationStore {
    klyro_core::util::load_json_or_default(&store_path(data_dir))
}

fn save_store(data_dir: &Path, store: &ReplicationStore) -> Result<(), String> {
    klyro_core::util::save_json_atomic(&store_path(data_dir), store, None)
}

pub fn inspect_replication_overview(data_dir: &Path) -> ReplicationOverview {
    let store = load_store(data_dir);
    ReplicationOverview {
        rsync_installed: klyro_host_ops::host::binary_exists("rsync"),
        rclone_installed: klyro_host_ops::host::binary_exists("rclone"),
        zfs_installed: klyro_host_ops::host::binary_exists("zfs"),
        jobs: store.jobs,
        history: store.history,
    }
}

pub fn upsert_replication_job(data_dir: &Path, mut job: ReplicationJob) -> Result<ReplicationJob, String> {
    job.id = validate_job_id(&job.id)?;
    job.name = if job.name.trim().is_empty() {
        job.id.clone()
    } else {
        job.name.trim().to_string()
    };
    let engine = job.engine.trim().to_ascii_lowercase();
    if !matches!(engine.as_str(), "rsync" | "zfs" | "rclone") {
        return Err(format!("unsupported engine '{engine}' (expected rsync, zfs, or rclone)"));
    }
    job.engine = engine;
    job.source = validate_endpoint(&job.source)?;
    job.destination = validate_endpoint(&job.destination)?;
    if job.ssh_port == 0 {
        job.ssh_port = 22;
    }

    let _g = store_lock();
    let mut store = load_store(data_dir);
    if let Some(existing) = store.jobs.iter_mut().find(|j| j.id == job.id) {
        job.last_run_ms = existing.last_run_ms;
        job.last_ok = existing.last_ok;
        job.last_summary = existing.last_summary.clone();
        *existing = job.clone();
    } else {
        store.jobs.push(job.clone());
    }
    save_store(data_dir, &store)?;
    Ok(job)
}

pub fn delete_replication_job(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid = validate_job_id(id)?;
    let _g = store_lock();
    let mut store = load_store(data_dir);
    let before = store.jobs.len();
    store.jobs.retain(|j| j.id != valid);
    if store.jobs.len() == before {
        return Err(format!("replication job '{valid}' not found"));
    }
    save_store(data_dir, &store)?;
    Ok(format!("Deleted replication job '{valid}'"))
}

pub fn build_rsync_args(job: &ReplicationJob, dry_run: bool) -> Vec<String> {
    let mut args = vec!["-aH".to_string(), "--stats".to_string()];
    if job.compress {
        args.push("-z".to_string());
    }
    if job.delete_extraneous {
        args.push("--delete".to_string());
    }
    if job.bwlimit_kbps > 0 {
        args.push(format!("--bwlimit={}", job.bwlimit_kbps));
    }
    if dry_run {
        args.push("--dry-run".to_string());
        args.push("--itemize-changes".to_string());
    }
    if job.source.contains(':') || job.destination.contains(':') {
        args.push("-e".to_string());
        args.push(format!(
            "ssh -p {} -o BatchMode=yes -o StrictHostKeyChecking=accept-new",
            job.ssh_port
        ));
    }
    args.push(job.source.clone());
    args.push(job.destination.clone());
    args
}

pub fn build_rclone_args(job: &ReplicationJob, dry_run: bool) -> Vec<String> {
    let mut args = vec![
        if job.delete_extraneous { "sync" } else { "copy" }.to_string(),
        job.source.clone(),
        job.destination.clone(),
        "--stats-one-line".to_string(),
        "-v".to_string(),
    ];
    if job.bwlimit_kbps > 0 {
        args.push(format!("--bwlimit={}K", job.bwlimit_kbps));
    }
    if dry_run {
        args.push("--dry-run".to_string());
    }
    args
}

async fn run_streamed_cmd(
    tasks: &TaskHub,
    tid: &str,
    bin: &str,
    args: &[String],
) -> Result<String, String> {
    tasks.append_log(tid, format!("$ {bin} {}", args.join(" ")), Some(15));
    let mut child = Command::new(bin)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch {bin}: {e}"))?;

    let mut summary_hint = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if trimmed.starts_with("Total transferred file size:")
                    || trimmed.starts_with("Transferred:")
                {
                    summary_hint = trimmed.to_string();
                }
                tasks.append_log(tid, trimmed.to_string(), None);
            }
        }
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("{bin} wait error: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{bin} failed with status {:?}", out.status.code())
        } else {
            err
        });
    }
    Ok(if summary_hint.is_empty() {
        format!("{bin} completed")
    } else {
        summary_hint
    })
}

async fn run_zfs_replication(
    tasks: &TaskHub,
    tid: &str,
    job: &ReplicationJob,
    dry_run: bool,
) -> Result<String, String> {
    let ts = now_unix_ms() / 1000;
    let snap_tag = format!("klyro-repl-{ts}");
    let new_snap = format!("{}@{snap_tag}", job.source);

    // Find previous klyro-repl-* snapshot for incremental send
    let prev_out = Command::new("zfs")
        .args(["list", "-H", "-t", "snapshot", "-o", "name", "-s", "creation", "-d", "1", &job.source])
        .output()
        .await
        .map_err(|e| format!("zfs list failed: {e}"))?;
    let prev_snaps: Vec<String> = String::from_utf8_lossy(&prev_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| s.contains("@klyro-repl-"))
        .map(String::from)
        .collect();
    let prev_snap = prev_snaps.last().cloned();

    if dry_run {
        let mode = prev_snap
            .as_deref()
            .map(|p| format!("incremental from {p}"))
            .unwrap_or_else(|| "full initial stream".to_string());
        let msg = format!("Dry-run: would snapshot {new_snap} and send ({mode}) -> {}", job.destination);
        tasks.append_log(tid, msg.clone(), Some(90));
        return Ok(msg);
    }

    tasks.append_log(tid, format!("Taking snapshot {new_snap}…"), Some(20));
    let snap_out = Command::new("zfs")
        .args(["snapshot", &new_snap])
        .output()
        .await
        .map_err(|e| format!("zfs snapshot failed: {e}"))?;
    if !snap_out.status.success() {
        return Err(String::from_utf8_lossy(&snap_out.stderr).trim().to_string());
    }

    let send_args: Vec<String> = if let Some(ref prev) = prev_snap {
        vec!["send".into(), "-i".into(), prev.clone(), new_snap.clone()]
    } else {
        vec!["send".into(), new_snap.clone()]
    };
    tasks.append_log(tid, format!("Streaming zfs {} -> {}", send_args.join(" "), job.destination), Some(50));

    let mut send_child = Command::new("zfs")
        .args(&send_args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("zfs send spawn failed: {e}"))?;
    let mut send_stdout = send_child
        .stdout
        .take()
        .ok_or_else(|| "zfs send stdout unavailable".to_string())?;

    let mut recv_cmd = if let Some((remote_host, remote_ds)) = job.destination.split_once(':') {
        let mut c = Command::new("ssh");
        c.args([
            "-p",
            &job.ssh_port.to_string(),
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=accept-new",
            remote_host,
            "zfs",
            "recv",
            "-F",
            remote_ds,
        ]);
        c
    } else {
        let mut c = Command::new("zfs");
        c.args(["recv", "-F", &job.destination]);
        c
    };

    let mut recv_child = recv_cmd
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("zfs recv spawn failed: {e}"))?;
    let mut recv_stdin = recv_child
        .stdin
        .take()
        .ok_or_else(|| "zfs recv stdin unavailable".to_string())?;

    let copied = tokio::io::copy(&mut send_stdout, &mut recv_stdin)
        .await
        .map_err(|e| format!("ZFS stream pipe error: {e}"))?;
    drop(recv_stdin);

    let send_res = send_child.wait_with_output().await.map_err(|e| e.to_string())?;
    let recv_res = recv_child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !send_res.status.success() {
        return Err(String::from_utf8_lossy(&send_res.stderr).trim().to_string());
    }
    if !recv_res.status.success() {
        return Err(String::from_utf8_lossy(&recv_res.stderr).trim().to_string());
    }

    // Prune older replication snapshots beyond retention count
    let keep = job.retention_snapshots.max(1) as usize;
    let mut all_snaps = prev_snaps;
    all_snaps.push(new_snap.clone());
    if all_snaps.len() > keep {
        for old in &all_snaps[..all_snaps.len() - keep] {
            let _ = Command::new("zfs").args(["destroy", old]).output().await;
        }
    }

    Ok(format!("Replicated {new_snap} ({copied} bytes streamed)"))
}

pub fn spawn_replication_run(
    data_dir: PathBuf,
    tasks: TaskHub,
    job_id: &str,
    dry_run: bool,
) -> Result<String, String> {
    let valid_id = validate_job_id(job_id)?;
    let job = {
        let _g = store_lock();
        load_store(&data_dir)
            .jobs
            .into_iter()
            .find(|j| j.id == valid_id)
            .ok_or_else(|| format!("replication job '{valid_id}' not found"))?
    };
    {
        let mut active = running_jobs().lock().expect("repl active lock");
        if !active.insert(valid_id.clone()) {
            return Err(format!("replication job '{valid_id}' is already running"));
        }
    }

    let label = if dry_run {
        format!("Dry-run sync '{}' ({})", job.name, job.engine)
    } else {
        format!("Replicate '{}' ({})", job.name, job.engine)
    };
    let task_id = tasks.start_task("nas.replication", label, &job.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let started_ms = now_unix_ms();
        let res = match job.engine.as_str() {
            "rsync" => {
                let args = build_rsync_args(&job, dry_run);
                run_streamed_cmd(&tasks, &tid, "rsync", &args).await
            }
            "rclone" => {
                let args = build_rclone_args(&job, dry_run);
                run_streamed_cmd(&tasks, &tid, "rclone", &args).await
            }
            "zfs" => run_zfs_replication(&tasks, &tid, &job, dry_run).await,
            other => Err(format!("unknown replication engine '{other}'")),
        };
        let finished_ms = now_unix_ms();
        let (ok, summary) = match res {
            Ok(msg) => {
                tasks.finish_task(&tid, true, msg.clone());
                (true, msg)
            }
            Err(err) => {
                tasks.finish_task(&tid, false, err.clone());
                (false, err)
            }
        };

        {
            let _g = store_lock();
            let mut st = load_store(&data_dir);
            if !dry_run
                && let Some(j) = st.jobs.iter_mut().find(|j| j.id == job.id)
            {
                j.last_run_ms = finished_ms;
                j.last_ok = Some(ok);
                j.last_summary = summary.clone();
            }
            st.history.insert(
                0,
                ReplicationRunRecord {
                    job_id: job.id.clone(),
                    job_name: job.name,
                    engine: job.engine,
                    started_ms,
                    finished_ms,
                    dry_run,
                    ok,
                    summary,
                },
            );
            st.history.truncate(50);
            let _ = save_store(&data_dir, &st);
        }
        running_jobs().lock().expect("repl active lock").remove(&job.id);
    });

    Ok(task_id)
}

/// Checks scheduled replication jobs every 60 seconds and launches due runs.
pub fn spawn_replication_scheduler(data_dir: PathBuf, tasks: TaskHub) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let now = now_unix_ms();
            let store = load_store(&data_dir);
            for job in store.jobs {
                if !job.enabled || job.schedule_interval_mins == 0 {
                    continue;
                }
                let due_ms = job.schedule_interval_mins.saturating_mul(60_000);
                if now.saturating_sub(job.last_run_ms) >= due_ms {
                    let _ = spawn_replication_run(data_dir.clone(), tasks.clone(), &job.id, false);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_rsync_and_rclone_commands_safely() {
        let job = ReplicationJob {
            id: "offsite".into(),
            name: "Offsite Media".into(),
            engine: "rsync".into(),
            source: "/srv/media/".into(),
            destination: "backup@10.20.0.9:/mnt/backup/media".into(),
            schedule_interval_mins: 1440,
            enabled: true,
            delete_extraneous: true,
            compress: true,
            bwlimit_kbps: 25_000,
            ssh_port: 2222,
            retention_snapshots: 7,
            last_run_ms: 0,
            last_ok: None,
            last_summary: String::new(),
        };
        let rsync = build_rsync_args(&job, true);
        assert!(rsync.contains(&"--delete".to_string()));
        assert!(rsync.contains(&"--bwlimit=25000".to_string()));
        assert!(rsync.contains(&"--dry-run".to_string()));
        assert!(rsync.iter().any(|a| a.contains("-p 2222")));

        let rclone = build_rclone_args(&job, false);
        assert_eq!(rclone[0], "sync");
        assert!(rclone.contains(&"--bwlimit=25000K".to_string()));

        assert!(validate_endpoint("/srv/media; rm -rf /").is_err());
    }
}
