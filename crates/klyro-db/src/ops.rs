//! Day-2 operations for managed databases: backups, restore, verification,
//! ZFS/reflink branching, live password rotation, and bounded query execution.

use crate::runtime::{
    container_name, oci_image_present, probe_db_state, run_systemctl, sync_db_files_and_unit,
    unit_name,
};
use crate::{
    DbBackupRecord, DbEngine, DbInstanceRecord, DbQueryResult, DbStorageBackend, ZfsParentOption,
    backups_dir, instance_dir, load_backups, load_registry, save_backups, save_registry,
};
use klyro_host_ops::progress::run_ctr_pull_with_progress;
use klyro_host_ops::{TaskHub, now_unix_ms};
use klyro_host_ops::host::resolve_binary;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const MAX_QUERY_OUTPUT_BYTES: usize = 256 * 1024;

pub async fn list_zfs_parent_datasets() -> Vec<ZfsParentOption> {
    let Some(zfs) = resolve_binary("zfs") else {
        return Vec::new();
    };
    let Ok(out) = Command::new(zfs)
        .args(["list", "-Hp", "-o", "name,avail", "-t", "filesystem"])
        .output()
        .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let name = parts.next()?.trim();
            let avail_bytes = parts.next()?.trim().parse::<u64>().ok()?;
            if name.is_empty() {
                return None;
            }
            Some(ZfsParentOption {
                name: name.to_string(),
                avail_bytes,
            })
        })
        .collect()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("readdir {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|e| format!("copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn truncate_utf8(bytes: &[u8], limit: usize) -> String {
    if bytes.len() <= limit {
        return String::from_utf8_lossy(bytes).to_string();
    }
    format!(
        "{}\n… [truncated at {} bytes]",
        String::from_utf8_lossy(&bytes[..limit]),
        limit
    )
}

pub fn spawn_backup(
    data_dir: PathBuf,
    tasks: TaskHub,
    rec: DbInstanceRecord,
    password: String,
    notes: String,
) -> String {
    let ts = now_unix_ms();
    let backup_id = format!("bk-{ts}");
    let ext = if rec.engine == DbEngine::Valkey {
        "rdb.gz"
    } else {
        "sql.gz"
    };
    let filename = format!("{backup_id}.{ext}");
    let title = format!("Backup {} ({filename})", rec.name);
    let task_id = tasks.start_task("db.backup", title, &rec.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let bdir = backups_dir(&data_dir, &rec.id);
        if let Err(e) = fs::create_dir_all(&bdir) {
            tasks.finish_task(&tid, false, format!("mkdir backups: {e}"));
            tasks.notify_state_changed("databases");
            return;
        }
        let Some(ctr) = resolve_binary("ctr") else {
            tasks.finish_task(&tid, false, "containerd (ctr) not found");
            tasks.notify_state_changed("databases");
            return;
        };
        let ctr_esc = shell_escape(&ctr.display().to_string());
        let out_path = bdir.join(&filename);
        let cid = container_name(&rec.id);
        let exec_id = format!("bk-{ts}");
        let vk_tls = if rec.tls_enabled { " --tls --insecure" } else { "" };
        let cmd_str = match rec.engine {
            DbEngine::Postgres => format!(
                "{ctr_esc} -n klyro tasks exec --exec-id {exec_id} {cid} sh -c 'PGPASSWORD={} pg_dump -h 127.0.0.1 -p {} -U {} {}' | gzip -c > {}",
                shell_escape(&password),
                rec.port,
                rec.username,
                rec.database,
                shell_escape(&out_path.display().to_string()),
            ),
            DbEngine::Mariadb => format!(
                "{ctr_esc} -n klyro tasks exec --exec-id {exec_id} {cid} sh -c 'MYSQL_PWD={} mariadb-dump -h 127.0.0.1 -P {} -u {} {}' | gzip -c > {}",
                shell_escape(&password),
                rec.port,
                rec.username,
                rec.database,
                shell_escape(&out_path.display().to_string()),
            ),
            DbEngine::Valkey => format!(
                "{ctr_esc} -n klyro tasks exec --exec-id {exec_id} {cid} sh -c 'REDISCLI_AUTH={} valkey-cli -p {}{vk_tls} --rdb /dev/stdout' | gzip -c > {}",
                shell_escape(&password),
                rec.port,
                shell_escape(&out_path.display().to_string()),
            ),
        };
        tasks.append_log(&tid, format!("Streaming {} backup to {filename}…", rec.engine.display_name()), None);
        let out = Command::new("bash")
            .args(["-o", "pipefail", "-c", &cmd_str])
            .output()
            .await;
        match out {
            Ok(res) if res.status.success() => {
                let size_bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                let mut backups = load_backups(&data_dir, &rec.id);
                backups.insert(
                    0,
                    DbBackupRecord {
                        id: backup_id,
                        db_id: rec.id.clone(),
                        filename: filename.clone(),
                        size_bytes,
                        created_at_ms: ts,
                        verified: false,
                        verified_at_ms: None,
                        notes,
                    },
                );
                let _ = save_backups(&data_dir, &rec.id, &backups);
                let mut reg = load_registry(&data_dir);
                if let Some(item) = reg.iter_mut().find(|r| r.id == rec.id) {
                    item.last_backup_at_ms = Some(ts);
                    let _ = save_registry(&data_dir, &reg);
                }
                tasks.finish_task(&tid, true, format!("Created backup {filename} ({size_bytes} bytes)"));
            }
            Ok(res) => {
                let _ = fs::remove_file(&out_path);
                let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
                tasks.finish_task(&tid, false, if err.is_empty() { "backup command failed".into() } else { err });
            }
            Err(e) => {
                let _ = fs::remove_file(&out_path);
                tasks.finish_task(&tid, false, format!("backup spawn failed: {e}"));
            }
        }
        tasks.notify_state_changed("databases");
    });

    task_id
}

pub fn spawn_restore(
    data_dir: PathBuf,
    tasks: TaskHub,
    rec: DbInstanceRecord,
    password: String,
    backup: DbBackupRecord,
) -> String {
    let title = format!("Restore {} from {}", rec.name, backup.filename);
    let task_id = tasks.start_task("db.restore", title, &rec.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let bpath = backups_dir(&data_dir, &rec.id).join(&backup.filename);
        if !bpath.is_file() {
            tasks.finish_task(&tid, false, format!("backup file {} missing", backup.filename));
            tasks.notify_state_changed("databases");
            return;
        }
        let cid = container_name(&rec.id);
        let exec_id = format!("rs-{}", now_unix_ms());
        let cmd_str = match rec.engine {
            DbEngine::Postgres => {
                let Some(ctr) = resolve_binary("ctr") else {
                    tasks.finish_task(&tid, false, "containerd (ctr) not found");
                    tasks.notify_state_changed("databases");
                    return;
                };
                format!(
                    "gzip -dc {} | {} -n klyro tasks exec --exec-id {exec_id} {cid} sh -c 'PGPASSWORD={} psql -h 127.0.0.1 -p {} -U {} -d {} -v ON_ERROR_STOP=1'",
                    shell_escape(&bpath.display().to_string()),
                    shell_escape(&ctr.display().to_string()),
                    shell_escape(&password),
                    rec.port,
                    rec.username,
                    rec.database,
                )
            }
            DbEngine::Mariadb => {
                let Some(ctr) = resolve_binary("ctr") else {
                    tasks.finish_task(&tid, false, "containerd (ctr) not found");
                    tasks.notify_state_changed("databases");
                    return;
                };
                format!(
                    "gzip -dc {} | {} -n klyro tasks exec --exec-id {exec_id} {cid} sh -c 'MYSQL_PWD={} mariadb -h 127.0.0.1 -P {} -u {} {}'",
                    shell_escape(&bpath.display().to_string()),
                    shell_escape(&ctr.display().to_string()),
                    shell_escape(&password),
                    rec.port,
                    rec.username,
                    rec.database,
                )
            }
            DbEngine::Valkey => {
                let dst = instance_dir(&data_dir, &rec.id).join("data").join("dump.rdb");
                format!(
                    "gzip -dc {} > {}",
                    shell_escape(&bpath.display().to_string()),
                    shell_escape(&dst.display().to_string()),
                )
            }
        };
        let out = Command::new("bash")
            .args(["-o", "pipefail", "-c", &cmd_str])
            .output()
            .await;
        match out {
            Ok(res) if res.status.success() => {
                if rec.engine == DbEngine::Valkey {
                    let _ = run_systemctl(&["restart", &unit_name(&rec.id)]).await;
                }
                tasks.finish_task(&tid, true, format!("Restored {} from {}", rec.name, backup.filename));
            }
            Ok(res) => {
                let err = String::from_utf8_lossy(&res.stderr).trim().to_string();
                tasks.finish_task(&tid, false, if err.is_empty() { "restore failed".into() } else { err });
            }
            Err(e) => tasks.finish_task(&tid, false, format!("restore spawn failed: {e}")),
        }
        tasks.notify_state_changed("databases");
    });

    task_id
}

pub async fn verify_backup(
    data_dir: &Path,
    db_id: &str,
    backup_id: &str,
) -> Result<DbBackupRecord, String> {
    let mut backups = load_backups(data_dir, db_id);
    let idx = backups
        .iter()
        .position(|b| b.id == backup_id)
        .ok_or_else(|| format!("backup '{backup_id}' not found"))?;
    let bpath = backups_dir(data_dir, db_id).join(&backups[idx].filename);
    let meta = fs::metadata(&bpath).map_err(|_| "backup file missing on disk".to_string())?;
    if meta.len() == 0 {
        return Err("backup file is empty".into());
    }
    let out = Command::new("gzip")
        .args(["-t"])
        .arg(&bpath)
        .output()
        .await
        .map_err(|e| format!("gzip -t failed: {e}"))?;
    if !out.status.success() {
        return Err("backup archive integrity check (gzip -t) failed".into());
    }
    let now = now_unix_ms();
    backups[idx].verified = true;
    backups[idx].verified_at_ms = Some(now);
    backups[idx].size_bytes = meta.len();
    let updated = backups[idx].clone();
    save_backups(data_dir, db_id, &backups)?;

    let mut reg = load_registry(data_dir);
    if let Some(item) = reg.iter_mut().find(|r| r.id == db_id) {
        item.last_verified_at_ms = Some(now);
        let _ = save_registry(data_dir, &reg);
    }
    Ok(updated)
}

pub fn delete_backup(data_dir: &Path, db_id: &str, backup_id: &str) -> Result<(), String> {
    let mut backups = load_backups(data_dir, db_id);
    let Some(idx) = backups.iter().position(|b| b.id == backup_id) else {
        return Err(format!("backup '{backup_id}' not found"));
    };
    let removed = backups.remove(idx);
    let _ = fs::remove_file(backups_dir(data_dir, db_id).join(&removed.filename));
    save_backups(data_dir, db_id, &backups)
}

pub fn spawn_branch(
    data_dir: PathBuf,
    tasks: TaskHub,
    parent: DbInstanceRecord,
    new_rec: DbInstanceRecord,
    new_password: String,
) -> String {
    let title = format!("Branch {} → {}", parent.id, new_rec.id);
    let task_id = tasks.start_task("db.branch", title, &new_rec.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let new_sdir = instance_dir(&data_dir, &new_rec.id);
        let new_data = new_sdir.join("data");
        let parent_data = instance_dir(&data_dir, &parent.id).join("data");

        if parent.storage_backend == DbStorageBackend::ZfsDataset
            && let (Some(p_ds), Some(n_ds), Some(zfs)) = (
                parent.zfs_dataset.as_deref(),
                new_rec.zfs_dataset.as_deref(),
                resolve_binary("zfs"),
            )
        {
            let snap = format!("{p_ds}@branch-{}", new_rec.id);
            tasks.append_log(&tid, format!("$ zfs snapshot {snap}"), None);
            let s_out = Command::new(&zfs).args(["snapshot", &snap]).output().await;
            if let Ok(sr) = s_out
                && sr.status.success()
            {
                let _ = fs::create_dir_all(&new_data);
                let c_out = Command::new(&zfs)
                    .args([
                        "clone",
                        "-o",
                        &format!("mountpoint={}", new_data.display()),
                        &snap,
                        n_ds,
                    ])
                    .output()
                    .await;
                if let Err(e) = c_out {
                    let msg = format!("zfs clone failed: {e}");
                    tasks.finish_task(&tid, false, msg);
                    tasks.notify_state_changed("databases");
                    return;
                }
            } else {
                tasks.finish_task(&tid, false, format!("zfs snapshot {snap} failed"));
                tasks.notify_state_changed("databases");
                return;
            }
        } else if parent_data.is_dir() {
            tasks.append_log(&tid, "Copying parent data directory (reflink auto)…", None);
            let _ = fs::create_dir_all(&new_data);
            let src_dot = format!("{}/.", parent_data.display());
            let cp = Command::new("cp")
                .args(["-a", "--reflink=auto", &src_dot, &new_data.display().to_string()])
                .output()
                .await;
            if !cp.is_ok_and(|o| o.status.success())
                && let Err(e) = copy_dir_recursive(&parent_data, &new_data)
            {
                tasks.finish_task(&tid, false, e);
                tasks.notify_state_changed("databases");
                return;
            }
        }

        if !oci_image_present(&new_rec.oci_image).await
            && let Err(err) = run_ctr_pull_with_progress(&tasks, &tid, &new_rec.oci_image).await
        {
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("databases");
            return;
        }
        if let Err(err) = sync_db_files_and_unit(&data_dir, &new_rec, &new_password) {
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("databases");
            return;
        }
        let _ = run_systemctl(&["daemon-reload"]).await;
        let unit = unit_name(&new_rec.id);
        let _ = run_systemctl(&["start", &unit]).await;
        tasks.finish_task(&tid, true, format!("Branch '{}' created and started on port {}", new_rec.id, new_rec.port));
        tasks.notify_state_changed("databases");
    });

    task_id
}

pub async fn exec_query(
    rec: &DbInstanceRecord,
    password: &str,
    query: &str,
) -> Result<DbQueryResult, String> {
    if probe_db_state(&rec.id) != "running" {
        return Err("database is not running — start it before running queries".into());
    }
    let ctr = resolve_binary("ctr").ok_or_else(|| "containerd (ctr) not found".to_string())?;
    let cid = container_name(&rec.id);
    let exec_id = format!("q-{}", now_unix_ms());
    let shell_cmd = match rec.engine {
        DbEngine::Postgres => format!(
            "PGPASSWORD={} psql -h 127.0.0.1 -p {} -U {} -d {} -X -v ON_ERROR_STOP=1",
            shell_escape(password),
            rec.port,
            rec.username,
            rec.database
        ),
        DbEngine::Mariadb => format!(
            "MYSQL_PWD={} mariadb -h 127.0.0.1 -P {} -u {} {}",
            shell_escape(password),
            rec.port,
            rec.username,
            rec.database
        ),
        DbEngine::Valkey => {
            let vk_tls = if rec.tls_enabled { " --tls --insecure" } else { "" };
            format!(
                "REDISCLI_AUTH={} valkey-cli -p {}{vk_tls} --no-auth-warning",
                shell_escape(password),
                rec.port
            )
        }
    };
    let start = Instant::now();
    let mut child = Command::new(ctr)
        .args(["-n", "klyro", "tasks", "exec", "--exec-id", &exec_id, &cid, "sh", "-c", &shell_cmd])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to exec query: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = query.to_string();
        if !payload.ends_with('\n') {
            payload.push('\n');
        }
        let _ = stdin.write_all(payload.as_bytes()).await;
    }

    let out = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
        .await
        .map_err(|_| "query timed out after 15 seconds".to_string())?
        .map_err(|e| format!("query execution failed: {e}"))?;

    Ok(DbQueryResult {
        ok: out.status.success(),
        output: truncate_utf8(&out.stdout, MAX_QUERY_OUTPUT_BYTES),
        error: truncate_utf8(&out.stderr, MAX_QUERY_OUTPUT_BYTES),
        duration_ms: start.elapsed().as_millis() as u64,
    })
}

pub async fn rotate_live_password(
    rec: &DbInstanceRecord,
    old_password: &str,
    new_password: &str,
) -> Result<(), String> {
    if probe_db_state(&rec.id) != "running" {
        return Ok(());
    }
    let escaped_new = new_password.replace('\'', "''");
    let stmt = match rec.engine {
        DbEngine::Postgres => format!("ALTER USER \"{}\" WITH PASSWORD '{escaped_new}';", rec.username),
        DbEngine::Mariadb => format!(
            "ALTER USER '{}'@'%' IDENTIFIED BY '{escaped_new}'; ALTER USER 'root'@'localhost' IDENTIFIED BY '{escaped_new}'; FLUSH PRIVILEGES;",
            rec.username
        ),
        DbEngine::Valkey => format!("CONFIG SET requirepass \"{}\"\n", new_password.replace('"', "")),
    };
    let res = exec_query(rec, old_password, &stmt).await?;
    if !res.ok {
        return Err(if res.error.trim().is_empty() {
            "live password rotation failed".into()
        } else {
            res.error.trim().to_string()
        });
    }
    Ok(())
}
