use super::BackupRecord;
use crate::service::ControlService;
use crate::system::progress::fmt_bytes;
use crate::system::{TaskProgress, now_unix_ms};
use klyro_core::manifest::{OffloadRoute, Workload};
use klyro_raft::StateCommand;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const CHUNK_SIZE: usize = 8 * 1024 * 1024; // 8 MiB chunks

fn workload_kind_label(w: &Workload) -> &'static str {
    match w {
        Workload::Vm(_) => "vm",
        Workload::Lxc(_) => "lxc",
        Workload::Oci(_) => "oci",
    }
}

fn dir_size_bytes(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total = total.saturating_add(dir_size_bytes(&entry.path()));
        }
    }
    total
}

/// Spawn a background task that archives a workload (manifest + VM disk or LXC rootfs),
/// compresses it, and uploads it in 8 MiB Vault-encrypted chunks to an S3 offload route.
pub fn spawn_workload_backup(
    svc: ControlService,
    workload_id: String,
    route_id: String,
    note: String,
    keep_last: Option<usize>,
) -> Result<String, String> {
    let st = svc.raft.state();
    let workload = st
        .workloads
        .get(&workload_id)
        .cloned()
        .ok_or_else(|| format!("workload '{workload_id}' not found"))?;
    let (bucket, encrypted) = match st.offloads.get(&route_id) {
        Some(OffloadRoute::S3(s3)) => (s3.bucket.clone(), s3.client_encryption),
        Some(_) => {
            return Err(format!(
                "offload route '{route_id}' is not an S3 offload route"
            ));
        }
        None => return Err(format!("offload route '{route_id}' not found")),
    };

    let backup_id = format!("bkp-{}-{}", workload_id, now_unix_ms());
    let task_id = svc.tasks.start_task(
        "backup.create",
        format!("Backup '{workload_id}' -> {route_id}"),
        &backup_id,
    );
    let tid = task_id.clone();

    tokio::spawn(async move {
        let res = run_backup_task(
            &svc,
            &tid,
            &backup_id,
            &workload_id,
            &workload,
            &route_id,
            &bucket,
            encrypted,
            &note,
            keep_last,
        )
        .await;
        match res {
            Ok(rec) => {
                svc.tasks.finish_task(
                    &tid,
                    true,
                    format!(
                        "Backed up '{}' ({} compressed across {} chunk(s))",
                        rec.workload_id,
                        fmt_bytes(rec.stored_bytes),
                        rec.chunk_count
                    ),
                );
            }
            Err(err) => {
                svc.tasks.append_log(&tid, err.clone(), None);
                svc.tasks.finish_task(&tid, false, err.clone());
                if svc.alerts.rules().backup_failure_alerts {
                    let sev = crate::system::alerts::AlertSeverity::Warning;
                    svc.alerts.emit("backup", &format!("backup_fail:{workload_id}"), sev, format!("Backup failed for '{workload_id}'"), err).await;
                }
            }
        }
        svc.tasks.notify_state_changed("offloads");
    });

    Ok(task_id)
}

#[allow(clippy::too_many_arguments)]
async fn run_backup_task(
    svc: &ControlService,
    task_id: &str,
    backup_id: &str,
    workload_id: &str,
    workload: &Workload,
    route_id: &str,
    bucket: &str,
    encrypted: bool,
    note: &str,
    keep_last: Option<usize>,
) -> Result<BackupRecord, String> {
    if super::restic::restic_available() {
        return super::restic::run_restic_backup(
            svc, task_id, backup_id, workload_id, workload,
            workload_kind_label(workload), route_id, bucket, note, keep_last,
        ).await;
    }
    let stage_dir = svc.data_dir.join("run").join(backup_id);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("mkdir staging failed: {e}"))?;
    let archive_path = stage_dir.join("payload.tar.gz");

    // 1. Write workload manifest JSON into staging dir
    let manifest_json = serde_json::to_string_pretty(workload)
        .map_err(|e| format!("serialize manifest: {e}"))?;
    fs::write(stage_dir.join("manifest.json"), &manifest_json)
        .map_err(|e| format!("write manifest.json: {e}"))?;

    // 2. Gather real disk / LXC rootfs files
    let mut tar_args: Vec<String> = vec![
        "-czSf".into(),
        archive_path.display().to_string(),
        "-C".into(),
        stage_dir.display().to_string(),
        "manifest.json".into(),
    ];
    let mut uncompressed_bytes = manifest_json.len() as u64;

    match workload {
        Workload::Vm(_) => {
            let disks_dir = svc.data_dir.join("disks");
            let raw_disk = disks_dir.join(format!("{workload_id}.raw"));
            if raw_disk.is_file() {
                uncompressed_bytes += dir_size_bytes(&raw_disk);
                tar_args.extend([
                    "-C".into(),
                    disks_dir.display().to_string(),
                    format!("{workload_id}.raw"),
                ]);
            }
            let seed_iso = disks_dir.join(format!("{workload_id}-cidata.iso"));
            if seed_iso.is_file() {
                uncompressed_bytes += dir_size_bytes(&seed_iso);
                tar_args.extend([
                    "-C".into(),
                    disks_dir.display().to_string(),
                    format!("{workload_id}-cidata.iso"),
                ]);
            }
        }
        Workload::Lxc(_) => {
            let lxc_root = svc.data_dir.join("lxc");
            let lxc_dir = lxc_root.join(workload_id);
            if lxc_dir.is_dir() {
                uncompressed_bytes += dir_size_bytes(&lxc_dir);
                tar_args.extend([
                    "-C".into(),
                    lxc_root.display().to_string(),
                    workload_id.to_string(),
                ]);
            }
        }
        Workload::Oci(_) => {}
    }

    svc.tasks.append_log(
        task_id,
        format!(
            "Compressing {} ({} source data)…",
            workload_id,
            fmt_bytes(uncompressed_bytes)
        ),
        None,
    );
    svc.tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: None,
            stage: Some("Compressing workload archive…".into()),
            ..Default::default()
        },
        Some(format!("Compressing {workload_id}…")),
    );

    let mut tar_child = Command::new("tar")
        .args(&tar_args)
        .spawn()
        .map_err(|e| format!("failed to run tar: {e}"))?;
    let mut ticker = tokio::time::interval(Duration::from_millis(300));
    let tar_status = loop {
        tokio::select! {
            res = tar_child.wait() => break res.map_err(|e| format!("tar wait: {e}"))?,
            _ = ticker.tick() => {
                if let Ok(meta) = tokio::fs::metadata(&archive_path).await {
                    svc.tasks.update_progress(
                        task_id,
                        TaskProgress {
                            progress_pct: None,
                            stage: Some("Compressing workload archive…".into()),
                            bytes_done: Some(meta.len()),
                            ..Default::default()
                        },
                        Some(format!("Compressed {} so far…", fmt_bytes(meta.len()))),
                    );
                }
            }
        }
    };
    if !tar_status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("tar compression exited with {tar_status}"));
    }

    let stored_bytes = tokio::fs::metadata(&archive_path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let prefix = format!("klyro-backups/{workload_id}/{backup_id}/");
    let mut file = tokio::fs::File::open(&archive_path)
        .await
        .map_err(|e| format!("open archive: {e}"))?;

    // 3. Stream 8 MiB chunks through S3GatewayState (Vault AES-256-GCM + NVMe cache + S3 offload)
    let mut chunk_idx: u32 = 0;
    let mut uploaded: u64 = 0;
    let started = Instant::now();
    let mut buf = vec![0u8; CHUNK_SIZE];

    loop {
        let mut filled = 0usize;
        while filled < CHUNK_SIZE {
            let n = file
                .read(&mut buf[filled..])
                .await
                .map_err(|e| format!("read archive chunk: {e}"))?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 && chunk_idx > 0 {
            break;
        }
        let chunk_key = format!("{prefix}chunk-{chunk_idx:05}.bin");
        let chunk_bytes = buf[..filled].to_vec();
        if let Err((_, _, msg)) = svc
            .s3_state
            .put_bucket_object(
                bucket,
                &chunk_key,
                "application/octet-stream".into(),
                chunk_bytes,
            )
            .await
        {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(format!("S3 chunk upload failed: {msg}"));
        }
        uploaded += filled as u64;
        chunk_idx += 1;

        let elapsed = started.elapsed().as_secs_f64().max(0.1);
        let speed_bps = ((uploaded as f64) / elapsed).round() as u64;
        let pct = if stored_bytes > 0 {
            ((uploaded as f64 / stored_bytes as f64) * 100.0).round().clamp(0.0, 99.0) as u8
        } else {
            99
        };
        let eta_secs = if speed_bps > 0 && stored_bytes > uploaded {
            Some((stored_bytes - uploaded) / speed_bps)
        } else {
            None
        };
        svc.tasks.update_progress(
            task_id,
            TaskProgress {
                progress_pct: Some(pct),
                stage: Some(format!("Uploading encrypted chunk {chunk_idx}")),
                bytes_done: Some(uploaded),
                bytes_total: Some(stored_bytes),
                speed_bps: Some(speed_bps),
                eta_secs,
            },
            Some(format!(
                "Uploaded {} / {} to {bucket}",
                fmt_bytes(uploaded),
                fmt_bytes(stored_bytes)
            )),
        );
        if filled < CHUNK_SIZE {
            break;
        }
    }

    let rec = BackupRecord {
        id: backup_id.to_string(),
        workload_id: workload_id.to_string(),
        workload_kind: workload_kind_label(workload).into(),
        route_id: route_id.to_string(),
        bucket: bucket.to_string(),
        object_prefix: prefix.clone(),
        chunk_count: chunk_idx,
        uncompressed_bytes,
        stored_bytes,
        encrypted,
        created_at_ms: now_unix_ms(),
        status: "completed".into(),
        note: note.to_string(),
        engine: "chunked".into(),
        snapshot_id: None,
    };
    if let Ok(meta_bytes) = serde_json::to_vec_pretty(&rec) {
        let _ = svc.s3_state.put_bucket_object(bucket, &format!("{prefix}meta.json"), "application/json".into(), meta_bytes).await;
    }
    let _ = fs::remove_dir_all(&stage_dir);
    svc.backups.record_backup(rec.clone());
    if let Some(keep) = keep_last {
        for old in svc.backups.expired_backups_for(workload_id, route_id, keep) {
            let _ = delete_backup_and_objects(svc, &old.id).await;
            svc.tasks.append_log(task_id, format!("Pruned old backup '{}' (keep_last={keep})", old.id), None);
        }
    }
    let _ = crate::system::sample_route_storage(svc, route_id).await;
    Ok(rec)
}

/// Delete a backup record and its remote restic snapshot or encrypted S3 chunks.
pub async fn delete_backup_and_objects(svc: &ControlService, backup_id: &str) -> Result<(), String> {
    let rec = svc.backups.remove_backup_record(backup_id).ok_or_else(|| format!("backup '{backup_id}' not found"))?;
    if rec.engine == "restic" {
        return super::restic::delete_restic_snapshot(svc, &rec).await;
    }
    for i in 0..rec.chunk_count {
        let key = format!("{}chunk-{i:05}.bin", rec.object_prefix);
        let _ = svc.s3_state.delete_bucket_object(&rec.bucket, &key).await;
    }
    let _ = svc.s3_state.delete_bucket_object(&rec.bucket, &format!("{}meta.json", rec.object_prefix)).await;
    Ok(())
}

/// Spawn a background restore task that downloads & decrypts chunks from S3 offload,
/// restores the VM disk or LXC rootfs, and commits the workload manifest into Raft.
pub fn spawn_workload_restore(
    svc: ControlService,
    backup_id: String,
    target_workload_id: Option<String>,
) -> Result<String, String> {
    let rec = svc
        .backups
        .get_backup(&backup_id)
        .ok_or_else(|| format!("backup '{backup_id}' not found"))?;
    let target_id = target_workload_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| rec.workload_id.clone());

    let task_id = svc.tasks.start_task(
        "backup.restore",
        format!("Restore '{}' -> '{target_id}'", rec.id),
        &target_id,
    );
    let tid = task_id.clone();

    tokio::spawn(async move {
        match run_restore_task(&svc, &tid, &rec, &target_id).await {
            Ok(()) => {
                svc.tasks.finish_task(
                    &tid,
                    true,
                    format!("Restored backup '{}' as workload '{target_id}'", rec.id),
                );
            }
            Err(err) => {
                svc.tasks.append_log(&tid, err.clone(), None);
                svc.tasks.finish_task(&tid, false, err.clone());
                if svc.alerts.rules().backup_failure_alerts {
                    let sev = crate::system::alerts::AlertSeverity::Warning;
                    svc.alerts.emit("backup", &format!("restore_fail:{target_id}"), sev, format!("Restore failed for '{target_id}'"), err).await;
                }
            }
        }
        svc.tasks.notify_state_changed("workloads");
    });

    Ok(task_id)
}

async fn run_restore_task(
    svc: &ControlService,
    task_id: &str,
    rec: &BackupRecord,
    target_id: &str,
) -> Result<(), String> {
    // 1. Stop target workload if currently running
    if let Some(existing) = svc.raft.state().workloads.get(target_id).cloned() {
        let _ = svc.workloads.stop(target_id, &existing, true).await;
    }

    let stage_dir = svc
        .data_dir
        .join("run")
        .join(format!("restore-{}", now_unix_ms()));
    fs::create_dir_all(&stage_dir).map_err(|e| format!("mkdir restore staging: {e}"))?;
    if rec.engine == "restic" {
        let extract_dir = super::restic::run_restic_restore(svc, task_id, rec, &stage_dir).await?;
        return finalize_restored_workload(svc, rec, target_id, &extract_dir, &stage_dir).await;
    }
    let archive_path = stage_dir.join("payload.tar.gz");
    let mut out_file = tokio::fs::File::create(&archive_path)
        .await
        .map_err(|e| format!("create restore archive: {e}"))?;

    // 2. Download & decrypt chunks sequentially
    let mut downloaded: u64 = 0;
    let started = Instant::now();
    for i in 0..rec.chunk_count {
        let key = format!("{}chunk-{i:05}.bin", rec.object_prefix);
        let obj = svc
            .s3_state
            .get_bucket_object(&rec.bucket, &key)
            .await
            .map_err(|(_, _, msg)| format!("failed downloading chunk {i}: {msg}"))?;
        out_file
            .write_all(&obj.bytes)
            .await
            .map_err(|e| format!("write chunk {i}: {e}"))?;
        downloaded += obj.bytes.len() as u64;
        let elapsed = started.elapsed().as_secs_f64().max(0.1);
        let speed_bps = ((downloaded as f64) / elapsed).round() as u64;
        let pct = if rec.stored_bytes > 0 {
            ((downloaded as f64 / rec.stored_bytes as f64) * 85.0)
                .round()
                .clamp(0.0, 85.0) as u8
        } else {
            85
        };
        svc.tasks.update_progress(
            task_id,
            TaskProgress {
                progress_pct: Some(pct),
                stage: Some(format!("Downloading chunk {}/{}", i + 1, rec.chunk_count)),
                bytes_done: Some(downloaded),
                bytes_total: Some(rec.stored_bytes),
                speed_bps: Some(speed_bps),
                eta_secs: None,
            },
            Some(format!("Downloaded {} / {}", fmt_bytes(downloaded), fmt_bytes(rec.stored_bytes))),
        );
    }
    out_file.flush().await.map_err(|e| format!("flush: {e}"))?;
    drop(out_file);

    // 3. Extract archive
    svc.tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(90),
            stage: Some("Extracting disk & manifest…".into()),
            ..Default::default()
        },
        Some("Extracting restored workload data…".into()),
    );
    let extract_dir = stage_dir.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| format!("mkdir extract: {e}"))?;
    let status = Command::new("tar")
        .args(["-xzSf", &archive_path.display().to_string(), "-C", &extract_dir.display().to_string()])
        .status()
        .await
        .map_err(|e| format!("tar extract failed: {e}"))?;
    if !status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("tar extract exited with {status}"));
    }
    finalize_restored_workload(svc, rec, target_id, &extract_dir, &stage_dir).await
}

pub(super) async fn finalize_restored_workload(
    svc: &ControlService,
    rec: &BackupRecord,
    target_id: &str,
    extract_dir: &Path,
    stage_dir: &Path,
) -> Result<(), String> {
    let manifest_raw = fs::read_to_string(extract_dir.join("manifest.json"))
        .map_err(|e| format!("missing manifest.json in backup: {e}"))?;
    let workload: Workload = serde_json::from_str(&manifest_raw)
        .map_err(|e| format!("invalid manifest.json: {e}"))?;

    // 4. Move restored VM disk or LXC rootfs into place under `target_id`
    match &workload {
        Workload::Vm(_) => {
            let disks_dir = svc.data_dir.join("disks");
            let _ = fs::create_dir_all(&disks_dir);
            let src_raw = extract_dir.join(format!("{}.raw", rec.workload_id));
            if src_raw.is_file() {
                let dst_raw = disks_dir.join(format!("{target_id}.raw"));
                let _ = fs::remove_file(&dst_raw);
                fs::rename(&src_raw, &dst_raw).map_err(|e| format!("move restored disk: {e}"))?;
            }
            let src_iso = extract_dir.join(format!("{}-cidata.iso", rec.workload_id));
            if src_iso.is_file() {
                let dst_iso = disks_dir.join(format!("{target_id}-cidata.iso"));
                let _ = fs::remove_file(&dst_iso);
                let _ = fs::rename(&src_iso, &dst_iso);
            }
        }
        Workload::Lxc(_) => {
            let lxc_root = svc.data_dir.join("lxc");
            let _ = fs::create_dir_all(&lxc_root);
            let src_lxc = extract_dir.join(&rec.workload_id);
            if src_lxc.is_dir() {
                let dst_lxc = lxc_root.join(target_id);
                let _ = fs::remove_dir_all(&dst_lxc);
                fs::rename(&src_lxc, &dst_lxc).map_err(|e| format!("move restored lxc: {e}"))?;
            }
        }
        Workload::Oci(_) => {}
    }

    // 5. Commit restored manifest into Raft
    let mut st = (*svc.raft.state()).clone();
    st.workloads.insert(target_id.to_string(), workload);
    svc.raft
        .commit(StateCommand::ApplyBundle {
            providers: st.providers,
            offloads: st.offloads,
            workloads: st.workloads,
        })
        .await
        .map_err(|e| format!("raft commit failed: {e}"))?;
    svc.sync_workload_dns(&svc.raft.state());
    let _ = fs::remove_dir_all(stage_dir);
    Ok(())
}

/// Background loop checking due backup schedules every 60 seconds.
pub fn spawn_backup_scheduler(svc: ControlService) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let due = svc.backups.due_schedules(now_unix_ms());
            if due.is_empty() {
                continue;
            }
            let all_workloads: Vec<String> = svc.raft.state().workloads.keys().cloned().collect();
            for sched in due {
                let targets: Vec<String> = if sched.workload_id == "*" {
                    all_workloads.clone()
                } else {
                    vec![sched.workload_id.clone()]
                };
                for wid in targets {
                    let _ = spawn_workload_backup(
                        svc.clone(),
                        wid,
                        sched.route_id.clone(),
                        format!("Scheduled ({}h)", sched.interval_hours),
                        Some(sched.keep_last),
                    );
                }
            }
        }
    });
}
