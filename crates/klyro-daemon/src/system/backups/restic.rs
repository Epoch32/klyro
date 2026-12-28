//! `restic` backup engine for deduplicated, encrypted, standalone-restorable S3 backups.

use super::BackupRecord;
use crate::service::ControlService;
use crate::system::progress::fmt_bytes;
use crate::system::{TaskProgress, now_unix_ms};
use klyro_core::manifest::{OffloadRoute, Provider, Workload};
use klyro_engine_s3::S3Credentials;
use klyro_vault::SealedSecret;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tracing::warn;

pub fn restic_available() -> bool {
    crate::system::host::resolve_binary("restic").is_some()
}

#[derive(Debug, Clone)]
pub struct ResticTarget {
    pub repo: String,
    pub password: String,
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
}

/// Formats a restic S3 repository URL pointing directly at the bucket prefix.
pub fn format_restic_s3_repo(endpoint: &str, bucket: &str) -> String {
    let ep = endpoint.trim().trim_end_matches('/');
    let bkt = bucket.trim().trim_matches('/');
    format!("s3:{ep}/{bkt}/klyro-restic")
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResticProgress {
    pub percent_done: f64,
    pub bytes_done: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResticSummary {
    pub snapshot_id: String,
    pub data_added: u64,
    pub total_bytes_processed: u64,
}

pub fn parse_restic_status_line(line: &str) -> Option<ResticProgress> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("message_type")?.as_str()? != "status" {
        return None;
    }
    Some(ResticProgress {
        percent_done: v.get("percent_done").and_then(|x| x.as_f64()).unwrap_or(0.0),
        bytes_done: v.get("bytes_done").and_then(|x| x.as_u64()).unwrap_or(0),
        total_bytes: v.get("total_bytes").and_then(|x| x.as_u64()).unwrap_or(0),
    })
}

pub fn parse_restic_summary_line(line: &str) -> Option<ResticSummary> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if v.get("message_type")?.as_str()? != "summary" {
        return None;
    }
    let snapshot_id = v.get("snapshot_id")?.as_str()?.trim().to_string();
    if snapshot_id.is_empty() {
        return None;
    }
    Some(ResticSummary {
        snapshot_id,
        data_added: v.get("data_added").and_then(|x| x.as_u64()).unwrap_or(0),
        total_bytes_processed: v
            .get("total_bytes_processed")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
    })
}

fn restic_password_path(data_dir: &Path, route_id: &str) -> PathBuf {
    data_dir.join("backups").join(format!("restic-{route_id}.pw.json"))
}

fn load_or_create_restic_password(svc: &ControlService, route_id: &str) -> Result<String, String> {
    let path = restic_password_path(&svc.data_dir, route_id);
    let aad = format!("backups/restic/{route_id}");
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(sealed) = serde_json::from_str::<SealedSecret>(&raw)
    {
        let bytes = svc
            .vault
            .unseal(&aad, &sealed)
            .map_err(|e| format!("failed to unseal restic password for '{route_id}': {e}"))?;
        let pw = String::from_utf8(bytes)
            .map_err(|e| format!("invalid UTF-8 in restic password: {e}"))?;
        if !pw.is_empty() {
            return Ok(pw);
        }
    }
    let pw = klyro_vault::random_hex(32);
    let sealed = svc
        .vault
        .seal(&aad, pw.as_bytes())
        .map_err(|e| format!("failed to seal restic password: {e}"))?;
    klyro_core::util::save_json_atomic(&path, &sealed, Some(0o600))?;
    Ok(pw)
}

async fn resolve_restic_target(
    svc: &ControlService,
    route_id: &str,
    bucket: &str,
) -> Result<ResticTarget, String> {
    let password = load_or_create_restic_password(svc, route_id)?;
    let upstream = {
        let st = svc.raft.state();
        if let Some(OffloadRoute::S3(s3)) = st.offloads.get(route_id)
            && let Some(cold) = s3.policy.cold_backend.as_ref()
            && let Some(prov_name) = cold.as_str().strip_prefix("provider.")
            && let Some(Provider::S3(prov)) = st.providers.get(prov_name)
        {
            let secret_path = prov
                .credentials
                .as_str()
                .strip_prefix("vault://")
                .unwrap_or(prov.credentials.as_str())
                .to_string();
            st.secrets
                .get(&secret_path)
                .cloned()
                .map(|sealed| (prov.endpoint.clone(), prov.region.clone(), secret_path, sealed))
        } else {
            None
        }
    };

    if let Some((endpoint, region, secret_path, sealed)) = upstream {
        let raw = svc
            .vault
            .unseal(&secret_path, &sealed)
            .map_err(|e| format!("unseal S3 provider credentials: {e}"))?;
        let creds = S3Credentials::parse_vault_bytes(&raw)
            .map_err(|e| format!("parse S3 provider credentials: {e}"))?;
        return Ok(ResticTarget {
            repo: format_restic_s3_repo(&endpoint, bucket),
            password,
            access_key: creds.access_key_id,
            secret_key: creds.secret_access_key,
            region,
        });
    }

    let creds = crate::http_api::offload_ops::ensure_route_s3_credentials(svc, route_id, false).await?;
    Ok(ResticTarget {
        repo: format_restic_s3_repo("http://127.0.0.1:9000", bucket),
        password,
        access_key: creds.access_key_id,
        secret_key: creds.secret_access_key,
        region: "us-east-1".to_string(),
    })
}

fn restic_command(bin: &Path, target: &ResticTarget) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env("RESTIC_REPOSITORY", &target.repo)
        .env("RESTIC_PASSWORD", &target.password)
        .env("AWS_ACCESS_KEY_ID", &target.access_key)
        .env("AWS_SECRET_ACCESS_KEY", &target.secret_key)
        .env("AWS_DEFAULT_REGION", &target.region);
    cmd
}

async fn ensure_repo_initialized(bin: &Path, target: &ResticTarget) -> Result<(), String> {
    let probe = restic_command(bin, target)
        .args(["cat", "config"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| format!("failed to execute restic: {e}"))?;
    if probe.success() {
        return Ok(());
    }
    let init = restic_command(bin, target)
        .args(["init"])
        .output()
        .await
        .map_err(|e| format!("failed to execute restic init: {e}"))?;
    if !init.status.success() {
        return Err(format!(
            "restic init failed: {}",
            String::from_utf8_lossy(&init.stderr).trim()
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn run_restic_backup(
    svc: &ControlService,
    task_id: &str,
    backup_id: &str,
    workload_id: &str,
    workload: &Workload,
    workload_kind: &str,
    route_id: &str,
    bucket: &str,
    note: &str,
    keep_last: Option<usize>,
) -> Result<BackupRecord, String> {
    let bin = crate::system::host::resolve_binary("restic")
        .ok_or_else(|| "restic binary not found".to_string())?;
    let target = resolve_restic_target(svc, route_id, bucket).await?;
    ensure_repo_initialized(&bin, &target).await?;

    let stage_dir = svc.data_dir.join("run").join(backup_id);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("mkdir staging failed: {e}"))?;
    let manifest_path = stage_dir.join("manifest.json");
    let manifest_json =
        serde_json::to_string_pretty(workload).map_err(|e| format!("serialize manifest: {e}"))?;
    fs::write(&manifest_path, &manifest_json).map_err(|e| format!("write manifest.json: {e}"))?;

    let mut backup_paths = vec![manifest_path.display().to_string()];
    match workload {
        Workload::Vm(_) => {
            let disks_dir = svc.data_dir.join("disks");
            let raw_disk = disks_dir.join(format!("{workload_id}.raw"));
            if raw_disk.is_file() {
                backup_paths.push(raw_disk.display().to_string());
            }
            let seed_iso = disks_dir.join(format!("{workload_id}-cidata.iso"));
            if seed_iso.is_file() {
                backup_paths.push(seed_iso.display().to_string());
            }
        }
        Workload::Lxc(_) => {
            let lxc_dir = svc.data_dir.join("lxc").join(workload_id);
            if lxc_dir.is_dir() {
                backup_paths.push(lxc_dir.display().to_string());
            }
        }
        Workload::Oci(_) => {}
    }

    svc.tasks.append_log(
        task_id,
        format!("Running deduplicated restic backup for '{workload_id}' → {}", target.repo),
        None,
    );

    let mut child = restic_command(&bin, &target)
        .args([
            "backup",
            "--json",
            "--tag",
            "klyro",
            "--tag",
            &format!("workload:{workload_id}"),
            "--tag",
            &format!("backup:{backup_id}"),
            "--",
        ])
        .args(&backup_paths)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn restic backup: {e}"))?;

    let mut summary: Option<ResticSummary> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(prog) = parse_restic_status_line(&line) {
                let pct = (prog.percent_done * 100.0).round().clamp(0.0, 99.0) as u8;
                svc.tasks.update_progress(
                    task_id,
                    TaskProgress {
                        progress_pct: Some(pct),
                        stage: Some("Deduplicating & uploading via restic…".into()),
                        bytes_done: Some(prog.bytes_done),
                        bytes_total: (prog.total_bytes > 0).then_some(prog.total_bytes),
                        ..Default::default()
                    },
                    Some(format!("Processed {}", fmt_bytes(prog.bytes_done))),
                );
            } else if let Some(s) = parse_restic_summary_line(&line) {
                summary = Some(s);
            }
        }
    }

    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("restic backup wait: {e}"))?;
    let _ = fs::remove_dir_all(&stage_dir);
    if !out.status.success() {
        return Err(format!(
            "restic backup failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let summary = summary.ok_or_else(|| "restic backup completed without JSON summary".to_string())?;

    let rec = BackupRecord {
        id: backup_id.to_string(),
        workload_id: workload_id.to_string(),
        workload_kind: workload_kind.to_string(),
        route_id: route_id.to_string(),
        bucket: bucket.to_string(),
        object_prefix: "klyro-restic/".to_string(),
        chunk_count: 1,
        uncompressed_bytes: summary.total_bytes_processed,
        stored_bytes: summary.data_added,
        encrypted: true,
        created_at_ms: now_unix_ms(),
        status: "completed".to_string(),
        note: note.to_string(),
        engine: "restic".to_string(),
        snapshot_id: Some(summary.snapshot_id),
    };
    svc.backups.record_backup(rec.clone());

    if let Some(keep) = keep_last {
        let keep_str = keep.to_string();
        let tag = format!("workload:{workload_id}");
        let forget = restic_command(&bin, &target)
            .args(["forget", "--tag", &tag, "--keep-last", &keep_str, "--prune"])
            .output()
            .await;
        if let Ok(o) = forget
            && !o.status.success()
        {
            warn!(
                workload = workload_id,
                stderr = %String::from_utf8_lossy(&o.stderr).trim(),
                "restic forget/prune returned non-zero"
            );
        }
        for old in svc.backups.expired_backups_for(workload_id, route_id, keep) {
            let _ = svc.backups.remove_backup_record(&old.id);
        }
    }

    let _ = crate::system::sample_route_storage(svc, route_id).await;
    Ok(rec)
}

fn find_named_entry(root: &Path, name: &str, want_dir: bool) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let matches_name = p.file_name().and_then(|n| n.to_str()) == Some(name);
        if matches_name && ((want_dir && p.is_dir()) || (!want_dir && p.is_file())) {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_named_entry(&p, name, want_dir)
        {
            return Some(found);
        }
    }
    None
}

/// Restores a restic snapshot and flattens `manifest.json` + disk/LXC payloads into `extract_dir`.
pub async fn run_restic_restore(
    svc: &ControlService,
    task_id: &str,
    rec: &BackupRecord,
    stage_dir: &Path,
) -> Result<PathBuf, String> {
    let snap_id = rec
        .snapshot_id
        .as_deref()
        .ok_or_else(|| format!("restic backup '{}' is missing snapshot_id", rec.id))?;
    let bin = crate::system::host::resolve_binary("restic")
        .ok_or_else(|| "restic binary not found".to_string())?;
    let target = resolve_restic_target(svc, &rec.route_id, &rec.bucket).await?;
    let raw_dir = stage_dir.join("restic-raw");
    let extract_dir = stage_dir.join("extracted");
    fs::create_dir_all(&raw_dir).map_err(|e| format!("mkdir restic-raw: {e}"))?;
    fs::create_dir_all(&extract_dir).map_err(|e| format!("mkdir extracted: {e}"))?;

    svc.tasks.update_progress(
        task_id,
        TaskProgress {
            progress_pct: Some(25),
            stage: Some(format!("Restoring restic snapshot {snap_id}…")),
            ..Default::default()
        },
        Some(format!("Restoring snapshot {snap_id} via restic")),
    );

    let out = restic_command(&bin, &target)
        .args(["restore", snap_id, "--target"])
        .arg(&raw_dir)
        .output()
        .await
        .map_err(|e| format!("failed to run restic restore: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "restic restore failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    if let Some(m) = find_named_entry(&raw_dir, "manifest.json", false) {
        let _ = fs::rename(m, extract_dir.join("manifest.json"));
    }
    let raw_name = format!("{}.raw", rec.workload_id);
    if let Some(p) = find_named_entry(&raw_dir, &raw_name, false) {
        let _ = fs::rename(p, extract_dir.join(&raw_name));
    }
    let iso_name = format!("{}-cidata.iso", rec.workload_id);
    if let Some(p) = find_named_entry(&raw_dir, &iso_name, false) {
        let _ = fs::rename(p, extract_dir.join(&iso_name));
    }
    if let Some(p) = find_named_entry(&raw_dir, &rec.workload_id, true) {
        let _ = fs::rename(p, extract_dir.join(&rec.workload_id));
    }
    Ok(extract_dir)
}

pub async fn delete_restic_snapshot(svc: &ControlService, rec: &BackupRecord) -> Result<(), String> {
    let Some(snap_id) = rec.snapshot_id.as_deref() else {
        return Ok(());
    };
    let Some(bin) = crate::system::host::resolve_binary("restic") else {
        warn!(backup_id = %rec.id, "restic not installed; removed local backup record only");
        return Ok(());
    };
    let target = resolve_restic_target(svc, &rec.route_id, &rec.bucket).await?;
    let out = restic_command(&bin, &target)
        .args(["forget", snap_id, "--prune"])
        .output()
        .await
        .map_err(|e| format!("failed to run restic forget: {e}"))?;
    if !out.status.success() {
        warn!(
            snapshot_id = snap_id,
            stderr = %String::from_utf8_lossy(&out.stderr).trim(),
            "restic forget returned non-zero (snapshot may already be pruned)"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_restic_s3_repo_url() {
        assert_eq!(
            format_restic_s3_repo("https://s3.example.com/", "/my-bucket/"),
            "s3:https://s3.example.com/my-bucket/klyro-restic"
        );
    }

    #[test]
    fn parses_restic_json_status_and_summary() {
        let status = r#"{"message_type":"status","percent_done":0.42,"bytes_done":4200,"total_bytes":10000}"#;
        assert_eq!(
            parse_restic_status_line(status),
            Some(ResticProgress {
                percent_done: 0.42,
                bytes_done: 4200,
                total_bytes: 10000,
            })
        );
        let summary = r#"{"message_type":"summary","snapshot_id":"abc12345","data_added":1024,"total_bytes_processed":8192}"#;
        assert_eq!(
            parse_restic_summary_line(summary),
            Some(ResticSummary {
                snapshot_id: "abc12345".into(),
                data_added: 1024,
                total_bytes_processed: 8192,
            })
        );
        assert_eq!(parse_restic_status_line(summary), None);
        assert_eq!(parse_restic_summary_line(status), None);
    }
}
