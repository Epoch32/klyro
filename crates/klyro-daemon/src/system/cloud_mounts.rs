use crate::service::ControlService;
use crate::system::now_unix_ms;
use klyro_core::manifest::OffloadRoute;
use klyro_engine_s3::S3Credentials;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudMountSpec {
    pub route_id: String,
    pub bucket: String,
    pub mount_path: String,
    pub cache_max_size: String,
    pub read_only: bool,
    pub auto_mount: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudMountStatus {
    #[serde(flatten)]
    pub spec: CloudMountSpec,
    pub mounted: bool,
    pub pid: Option<u32>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CloudMountsFile {
    mounts: BTreeMap<String, CloudMountSpec>,
}

#[derive(Debug, Default)]
struct RuntimeMountState {
    pid: Option<u32>,
    last_error: Option<String>,
}

#[derive(Clone)]
pub struct CloudMountManager {
    state_path: PathBuf,
    vfs_cache_root: PathBuf,
    specs: Arc<RwLock<BTreeMap<String, CloudMountSpec>>>,
    runtime: Arc<RwLock<BTreeMap<String, RuntimeMountState>>>,
}

impl CloudMountManager {
    pub fn open(data_dir: &Path) -> Self {
        let state_path = data_dir.join("cloud_mounts.json");
        let vfs_cache_root = data_dir.join("vfs-cache");
        let loaded = fs::read_to_string(&state_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<CloudMountsFile>(&raw).ok())
            .map(|f| f.mounts)
            .unwrap_or_default();
        Self {
            state_path,
            vfs_cache_root,
            specs: Arc::new(RwLock::new(loaded)),
            runtime: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    fn persist(&self) {
        let map = self.specs.read().expect("cloud mounts lock").clone();
        let file = CloudMountsFile { mounts: map };
        let _ = klyro_core::util::save_json_atomic(&self.state_path, &file, None);
    }

    pub fn upsert(&self, spec: CloudMountSpec) -> CloudMountSpec {
        self.specs
            .write()
            .expect("cloud mounts lock")
            .insert(spec.route_id.clone(), spec.clone());
        self.persist();
        spec
    }

    pub fn get(&self, route_id: &str) -> Option<CloudMountSpec> {
        self.specs
            .read()
            .expect("cloud mounts lock")
            .get(route_id)
            .cloned()
    }

    pub fn remove(&self, route_id: &str) -> Option<CloudMountSpec> {
        let removed = self
            .specs
            .write()
            .expect("cloud mounts lock")
            .remove(route_id);
        self.runtime
            .write()
            .expect("cloud mounts rt lock")
            .remove(route_id);
        if removed.is_some() {
            self.persist();
        }
        removed
    }

    pub fn list_status(&self) -> Vec<CloudMountStatus> {
        let specs = self.specs.read().expect("cloud mounts lock").clone();
        let rt = self.runtime.read().expect("cloud mounts rt lock");
        let proc_mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
        specs
            .into_values()
            .map(|spec| {
                let mounted = is_path_mounted(&proc_mounts, &spec.mount_path);
                let r = rt.get(&spec.route_id);
                CloudMountStatus {
                    spec,
                    mounted,
                    pid: r.and_then(|x| x.pid),
                    last_error: r.and_then(|x| x.last_error.clone()),
                }
            })
            .collect()
    }

    pub fn set_runtime(&self, route_id: &str, pid: Option<u32>, last_error: Option<String>) {
        self.runtime.write().expect("cloud mounts rt lock").insert(
            route_id.to_string(),
            RuntimeMountState { pid, last_error },
        );
    }

    pub fn vfs_cache_dir(&self, route_id: &str) -> PathBuf {
        self.vfs_cache_root.join(route_id)
    }
}

pub use klyro_host_ops::is_path_mounted;

pub fn detect_mount_tools() -> (bool, bool) {
    let has_rclone = super::host::binary_exists("rclone");
    let has_fuse =
        super::host::binary_exists("fusermount3") || super::host::binary_exists("fusermount");
    (has_rclone, has_fuse)
}

pub fn validate_cache_size(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("10G".into());
    }
    let ok = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.');
    if !ok || trimmed.len() > 16 {
        return Err("cache_max_size must be a size like '10G', '50G', or '512M'".into());
    }
    Ok(trimmed.to_string())
}

pub fn default_mount_path(route_id: &str) -> String {
    format!("/run/klyro/fuse/{route_id}")
}

fn mount_env_path(data_dir: &Path, route_id: &str) -> PathBuf {
    data_dir.join("run").join(format!("cloud-mount-{route_id}.env"))
}

fn write_mount_env_file(path: &Path, creds: &S3Credentials) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir mount env dir: {e}"))?;
    }
    let body = format!(
        "RCLONE_CONFIG_KLYRO_TYPE=s3\n\
         RCLONE_CONFIG_KLYRO_PROVIDER=Other\n\
         RCLONE_CONFIG_KLYRO_ENDPOINT=http://127.0.0.1:9000\n\
         RCLONE_CONFIG_KLYRO_FORCE_PATH_STYLE=true\n\
         RCLONE_CONFIG_KLYRO_REGION=us-east-1\n\
         RCLONE_CONFIG_KLYRO_ACCESS_KEY_ID={}\n\
         RCLONE_CONFIG_KLYRO_SECRET_ACCESS_KEY={}\n",
        creds.access_key_id, creds.secret_access_key
    );
    fs::write(path, body).map_err(|e| format!("write mount env file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Mounts an S3 offload route as a local POSIX filesystem via `rclone mount` routed through
/// Klyro's local S3 gateway (`http://127.0.0.1:9000`) with Vault-sealed local credentials.
pub async fn mount_cloud_route(
    svc: &ControlService,
    route_id: &str,
) -> Result<CloudMountStatus, String> {
    let spec = svc
        .cloud_mounts
        .get(route_id)
        .ok_or_else(|| format!("cloud mount '{route_id}' is not configured"))?;

    let proc_mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    if is_path_mounted(&proc_mounts, &spec.mount_path) {
        return svc
            .cloud_mounts
            .list_status()
            .into_iter()
            .find(|s| s.spec.route_id == route_id)
            .ok_or_else(|| "mount state disappeared".into());
    }

    let rclone = super::host::resolve_binary("rclone").ok_or_else(|| {
        "rclone is not installed on this host — click 'Install rclone + FUSE3' first".to_string()
    })?;
    if !super::host::binary_exists("fusermount3") && !super::host::binary_exists("fusermount") {
        return Err(
            "fuse3 is not installed on this host — click 'Install rclone + FUSE3' first".into(),
        );
    }

    let bucket = {
        let st = svc.raft.state();
        match st.offloads.get(route_id) {
            Some(OffloadRoute::S3(s3)) => s3.bucket.clone(),
            _ => return Err(format!("S3 offload route '{route_id}' not found")),
        }
    };

    let creds = load_or_create_local_creds(svc, route_id).await?;
    fs::create_dir_all(&spec.mount_path)
        .map_err(|e| format!("failed to create mount dir '{}': {e}", spec.mount_path))?;
    let cache_dir = svc.cloud_mounts.vfs_cache_dir(route_id);
    fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("failed to create VFS cache dir '{}': {e}", cache_dir.display()))?;

    let mut args = vec![
        "mount".to_string(),
        format!("klyro:{bucket}"),
        spec.mount_path.clone(),
        "--vfs-cache-mode".into(),
        "full".into(),
        "--vfs-cache-max-size".into(),
        spec.cache_max_size.clone(),
        "--cache-dir".into(),
        cache_dir.display().to_string(),
        "--dir-cache-time".into(),
        "15s".into(),
        "--poll-interval".into(),
        "0".into(),
        "--allow-other".into(),
        "--s3-no-check-bucket".into(),
    ];
    if spec.read_only {
        args.push("--read-only".into());
    }

    if crate::workloads::systemd::systemd_transient_available() {
        let unit = crate::workloads::systemd::mount_service_unit(route_id);
        crate::workloads::systemd::stop_systemd_unit(&unit, false).await;
        let env_path = mount_env_path(&svc.data_dir, route_id);
        write_mount_env_file(&env_path, &creds)?;
        let fusermount_bin = super::host::resolve_binary("fusermount3")
            .or_else(|| super::host::resolve_binary("fusermount"))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "/usr/bin/fusermount3".to_string());
        let mut sd_args = vec![
            format!("--unit={unit}"),
            format!("--slice={}", crate::workloads::systemd::WORKLOADS_SLICE),
            format!("--description=Klyro Cloud Mount {route_id}"),
            "--property=Restart=on-failure".to_string(),
            "--property=RestartSec=5s".to_string(),
            format!("--property=EnvironmentFile={}", env_path.display()),
            format!("--property=ExecStopPost=-{fusermount_bin} -uz {}", spec.mount_path),
            "--property=StandardOutput=journal".to_string(),
            "--property=StandardError=journal".to_string(),
            "--".to_string(),
            rclone.display().to_string(),
        ];
        sd_args.extend(args.iter().cloned());
        let out = Command::new("systemd-run")
            .args(&sd_args)
            .output()
            .await
            .map_err(|e| format!("failed to launch systemd mount unit '{unit}': {e}"))?;
        if !out.status.success() {
            let err = format!(
                "systemd-run failed for '{unit}': {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            svc.cloud_mounts.set_runtime(route_id, None, Some(err.clone()));
            return Err(err);
        }

        let mut mounted = false;
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let m = fs::read_to_string("/proc/mounts").unwrap_or_default();
            if is_path_mounted(&m, &spec.mount_path) {
                mounted = true;
                break;
            }
        }
        if !mounted {
            crate::workloads::systemd::stop_systemd_unit(&unit, true).await;
            let err = format!(
                "timed out waiting for FUSE mount at '{}' (check journalctl -u {unit})",
                spec.mount_path
            );
            svc.cloud_mounts.set_runtime(route_id, None, Some(err.clone()));
            return Err(err);
        }
        let pid = crate::workloads::systemd::query_systemd_main_pid(&unit).await;
        svc.cloud_mounts.set_runtime(route_id, pid, None);
        info!(route_id, unit = %unit, mount_path = %spec.mount_path, ?pid, "mounted tiered cloud filesystem via systemd");
        return Ok(CloudMountStatus {
            spec,
            mounted: true,
            pid,
            last_error: None,
        });
    }

    let log_dir = svc.data_dir.join("logs");
    let _ = fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(format!("cloud-mount-{route_id}.log"));
    let log_file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&log_path)
        .map_err(|e| format!("open mount log: {e}"))?;
    let err_file = log_file.try_clone().map_err(|e| e.to_string())?;

    let mut child = Command::new(&rclone)
        .args(&args)
        .env("RCLONE_CONFIG_KLYRO_TYPE", "s3")
        .env("RCLONE_CONFIG_KLYRO_PROVIDER", "Other")
        .env("RCLONE_CONFIG_KLYRO_ENDPOINT", "http://127.0.0.1:9000")
        .env("RCLONE_CONFIG_KLYRO_FORCE_PATH_STYLE", "true")
        .env("RCLONE_CONFIG_KLYRO_REGION", "us-east-1")
        .env("RCLONE_CONFIG_KLYRO_ACCESS_KEY_ID", &creds.access_key_id)
        .env(
            "RCLONE_CONFIG_KLYRO_SECRET_ACCESS_KEY",
            &creds.secret_access_key,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .map_err(|e| format!("failed to launch rclone mount: {e}"))?;

    let pid = child.id();
    let mut mounted = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Ok(Some(exit)) = child.try_wait() {
            let tail = fs::read_to_string(&log_path).unwrap_or_default();
            let err = format!(
                "rclone mount exited immediately ({exit}): {}",
                tail.lines().last().unwrap_or("check mount log")
            );
            svc.cloud_mounts.set_runtime(route_id, None, Some(err.clone()));
            return Err(err);
        }
        let m = fs::read_to_string("/proc/mounts").unwrap_or_default();
        if is_path_mounted(&m, &spec.mount_path) {
            mounted = true;
            break;
        }
    }

    if !mounted {
        let _ = child.kill().await;
        let tail = fs::read_to_string(&log_path).unwrap_or_default();
        let err = format!(
            "timed out waiting for FUSE mount at '{}': {}",
            spec.mount_path,
            tail.lines().last().unwrap_or("no output")
        );
        svc.cloud_mounts.set_runtime(route_id, None, Some(err.clone()));
        return Err(err);
    }

    svc.cloud_mounts.set_runtime(route_id, pid, None);
    let mgr = svc.cloud_mounts.clone();
    let rid = route_id.to_string();
    tokio::spawn(async move {
        let _ = child.wait().await;
        mgr.set_runtime(&rid, None, None);
    });
    info!(route_id, mount_path = %spec.mount_path, ?pid, "mounted tiered cloud filesystem");

    Ok(CloudMountStatus {
        spec,
        mounted: true,
        pid,
        last_error: None,
    })
}

pub async fn unmount_cloud_route(svc: &ControlService, route_id: &str) -> Result<(), String> {
    let spec = svc
        .cloud_mounts
        .get(route_id)
        .ok_or_else(|| format!("cloud mount '{route_id}' not found"))?;
    let unit = crate::workloads::systemd::mount_service_unit(route_id);
    crate::workloads::systemd::stop_systemd_unit(&unit, false).await;
    let _ = fs::remove_file(mount_env_path(&svc.data_dir, route_id));
    if let Some(fm) = super::host::resolve_binary("fusermount3")
        .or_else(|| super::host::resolve_binary("fusermount"))
    {
        let _ = Command::new(fm)
            .args(["-uz", &spec.mount_path])
            .status()
            .await;
    } else if let Some(um) = super::host::resolve_binary("umount") {
        let _ = Command::new(um).args(["-l", &spec.mount_path]).status().await;
    }
    let pid = svc
        .cloud_mounts
        .runtime
        .read()
        .expect("rt lock")
        .get(route_id)
        .and_then(|r| r.pid);
    if let Some(p) = pid {
        let _ = Command::new("kill").args(["-TERM", &p.to_string()]).status().await;
    }
    svc.cloud_mounts.set_runtime(route_id, None, None);
    Ok(())
}

async fn load_or_create_local_creds(
    svc: &ControlService,
    route_id: &str,
) -> Result<S3Credentials, String> {
    crate::http_api::offload_ops::ensure_route_s3_credentials(svc, route_id, false).await
}

/// Auto-mounts all cloud mounts with `auto_mount = true`.
pub async fn mount_all_auto_cloud_mounts(svc: &ControlService) {
    let specs: Vec<CloudMountSpec> = svc
        .cloud_mounts
        .specs
        .read()
        .expect("cloud mounts lock")
        .values()
        .filter(|s| s.auto_mount)
        .cloned()
        .collect();
    for spec in specs {
        if let Err(e) = mount_cloud_route(svc, &spec.route_id).await {
            warn!(route_id = %spec.route_id, error = %e, "auto-mount cloud filesystem failed");
        }
    }
}

pub fn build_mount_spec(
    route_id: String,
    bucket: String,
    mount_path: Option<String>,
    cache_max_size: String,
    read_only: bool,
    auto_mount: bool,
) -> Result<CloudMountSpec, String> {
    let path = mount_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_mount_path(&route_id));
    if !path.starts_with('/') || path.contains("..") {
        return Err("mount_path must be an absolute path without '..'".into());
    }
    Ok(CloudMountSpec {
        route_id,
        bucket,
        mount_path: path,
        cache_max_size: validate_cache_size(&cache_max_size)?,
        read_only,
        auto_mount,
        created_at_ms: now_unix_ms(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_mounts_and_validates_cache_size() {
        let sample = "klyro:backups /run/klyro/fuse/r2_backups fuse.rclone rw,nosuid 0 0\n";
        assert!(is_path_mounted(sample, "/run/klyro/fuse/r2_backups"));
        assert!(!is_path_mounted(sample, "/run/klyro/fuse/other"));
        assert_eq!(validate_cache_size("20G").unwrap(), "20G");
        assert!(validate_cache_size("20G; rm -rf /").is_err());
    }
}
