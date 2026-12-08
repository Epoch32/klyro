use crate::system::TaskHub;
use crate::system::cloud_mounts::is_path_mounted;
use crate::system::host_manage::disk_ops::validate_managed_mountpoint;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergerfsPoolSpec {
    pub id: String,
    pub name: String,
    pub branches: Vec<String>,
    pub mountpoint: String,
    #[serde(default = "default_policy")]
    pub create_policy: String,
    #[serde(default = "default_min_free")]
    pub min_free_space: String,
    #[serde(default = "default_true")]
    pub persist_fstab: bool,
}

fn default_policy() -> String {
    "epmfs".to_string()
}

fn default_min_free() -> String {
    "10G".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct MergerfsPoolStatus {
    pub spec: MergerfsPoolSpec,
    pub mounted: bool,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapraidDataDisk {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapraidConfig {
    #[serde(default)]
    pub parity_files: Vec<String>,
    #[serde(default)]
    pub content_files: Vec<String>,
    #[serde(default)]
    pub data_disks: Vec<SnapraidDataDisk>,
    #[serde(default = "default_excludes")]
    pub excludes: Vec<String>,
    #[serde(default = "default_autosave")]
    pub autosave_gb: u32,
}

fn default_excludes() -> Vec<String> {
    vec![
        "*.unrecoverable".into(),
        "/tmp/".into(),
        "/lost+found/".into(),
        "*.!sync".into(),
        ".AppleDouble".into(),
        "._AppleDouble".into(),
        ".DS_Store".into(),
    ]
}

fn default_autosave() -> u32 {
    500
}

impl Default for SnapraidConfig {
    fn default() -> Self {
        Self {
            parity_files: Vec::new(),
            content_files: Vec::new(),
            data_disks: Vec::new(),
            excludes: default_excludes(),
            autosave_gb: default_autosave(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PoolingOverview {
    pub mergerfs_installed: bool,
    pub snapraid_installed: bool,
    pub pools: Vec<MergerfsPoolStatus>,
    pub snapraid: SnapraidConfig,
    pub snapraid_conf_preview: String,
}

pub fn validate_pool_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("pool id must be 1-40 chars of [a-zA-Z0-9_-]".into());
    }
    Ok(s.to_string())
}

pub fn validate_create_policy(raw: &str) -> Result<String, String> {
    let p = raw.trim().to_ascii_lowercase();
    match p.as_str() {
        "mfs" | "epmfs" | "ff" | "epff" | "lfs" | "eplfs" | "lus" | "rand" => Ok(p),
        _ => Err(format!("unsupported MergerFS policy '{p}'")),
    }
}

pub fn validate_abs_path(raw: &str) -> Result<String, String> {
    let p = raw.trim();
    if !p.starts_with('/')
        || p.len() < 2
        || p.contains("..")
        || p.contains(':')
        || !p
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'))
    {
        return Err(format!("invalid path '{p}'"));
    }
    Ok(p.trim_end_matches('/').to_string())
}

fn mergerfs_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("nas_mergerfs.json")
}

fn snapraid_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("nas_snapraid.json")
}

pub fn load_mergerfs_specs(data_dir: &Path) -> Vec<MergerfsPoolSpec> {
    let Ok(raw) = std::fs::read_to_string(mergerfs_store_path(data_dir)) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_mergerfs_specs(data_dir: &Path, list: &[MergerfsPoolSpec]) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    std::fs::write(mergerfs_store_path(data_dir), json).map_err(|e| e.to_string())
}

pub fn load_snapraid_config(data_dir: &Path) -> SnapraidConfig {
    let Ok(raw) = std::fs::read_to_string(snapraid_store_path(data_dir)) else {
        return SnapraidConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn render_mergerfs_fstab_line(spec: &MergerfsPoolSpec) -> String {
    let branches = spec.branches.join(":");
    let opts = format!(
        "defaults,allow_other,use_ino,cache.files=partial,dropcacheonclose=true,category.create={},minfreespace={},fsname=mergerfs-{}",
        spec.create_policy, spec.min_free_space, spec.id
    );
    format!(
        "{branches} {} fuse.mergerfs {opts} 0 0 # klyro-mergerfs:{}",
        spec.mountpoint, spec.id
    )
}

pub fn upsert_mergerfs_fstab(existing: &str, spec: &MergerfsPoolSpec, remove_only: bool) -> String {
    let marker = format!("# klyro-mergerfs:{}", spec.id);
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !l.contains(&marker))
        .map(String::from)
        .collect();
    if !remove_only {
        lines.push(render_mergerfs_fstab_line(spec));
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn render_snapraid_conf(cfg: &SnapraidConfig) -> String {
    let mut lines = vec![
        "# Managed by Klyro NAS — SnapRAID parity configuration".to_string(),
        String::new(),
    ];
    for (idx, p) in cfg.parity_files.iter().enumerate() {
        let key = if idx == 0 {
            "parity".to_string()
        } else {
            format!("{}-parity", idx + 1)
        };
        lines.push(format!("{key} {p}"));
    }
    if !cfg.parity_files.is_empty() {
        lines.push(String::new());
    }
    for c in &cfg.content_files {
        lines.push(format!("content {c}"));
    }
    if !cfg.content_files.is_empty() {
        lines.push(String::new());
    }
    for d in &cfg.data_disks {
        lines.push(format!("data {} {}", d.name, d.path));
    }
    if !cfg.data_disks.is_empty() {
        lines.push(String::new());
    }
    for ex in &cfg.excludes {
        if !ex.trim().is_empty() {
            lines.push(format!("exclude {}", ex.trim()));
        }
    }
    if cfg.autosave_gb > 0 {
        lines.push(String::new());
        lines.push(format!("autosave {}", cfg.autosave_gb));
    }
    lines.push(String::new());
    lines.join("\n")
}

fn bin_exists(paths: &[&str]) -> bool {
    paths.iter().any(|p| Path::new(p).exists())
}

async fn df_space(path: &str) -> (u64, u64, u64) {
    let Ok(out) = Command::new("df")
        .args(["-B1", "--output=size,used,avail", path])
        .output()
        .await
    else {
        return (0, 0, 0);
    };
    if !out.status.success() {
        return (0, 0, 0);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().nth(1) else {
        return (0, 0, 0);
    };
    let cols: Vec<u64> = line
        .split_whitespace()
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if cols.len() >= 3 {
        (cols[0], cols[1], cols[2])
    } else {
        (0, 0, 0)
    }
}

pub async fn inspect_pooling_overview(data_dir: &Path) -> PoolingOverview {
    let proc_mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let specs = load_mergerfs_specs(data_dir);
    let mut pools = Vec::with_capacity(specs.len());
    for spec in specs {
        let mounted = is_path_mounted(&proc_mounts, &spec.mountpoint);
        let (total_bytes, used_bytes, avail_bytes) = if mounted {
            df_space(&spec.mountpoint).await
        } else {
            (0, 0, 0)
        };
        pools.push(MergerfsPoolStatus {
            spec,
            mounted,
            total_bytes,
            used_bytes,
            avail_bytes,
        });
    }
    let snapraid = load_snapraid_config(data_dir);
    let preview = render_snapraid_conf(&snapraid);
    PoolingOverview {
        mergerfs_installed: bin_exists(&["/usr/bin/mergerfs", "/bin/mergerfs"]),
        snapraid_installed: bin_exists(&["/usr/bin/snapraid", "/usr/local/bin/snapraid"]),
        pools,
        snapraid,
        snapraid_conf_preview: preview,
    }
}

pub async fn upsert_mergerfs_pool(
    data_dir: &Path,
    mut spec: MergerfsPoolSpec,
    mount_now: bool,
) -> Result<MergerfsPoolSpec, String> {
    spec.id = validate_pool_id(&spec.id)?;
    spec.name = if spec.name.trim().is_empty() {
        spec.id.clone()
    } else {
        spec.name.trim().to_string()
    };
    spec.create_policy = validate_create_policy(&spec.create_policy)?;
    spec.mountpoint = validate_managed_mountpoint(&spec.mountpoint)?;
    if spec.mountpoint.is_empty() {
        return Err("mountpoint (under /mnt/ or /srv/) is required".into());
    }
    if spec.branches.is_empty() {
        return Err("at least one source branch path is required".into());
    }
    let mut clean_branches = Vec::with_capacity(spec.branches.len());
    for b in &spec.branches {
        clean_branches.push(validate_abs_path(b)?);
    }
    spec.branches = clean_branches;
    let mf = spec.min_free_space.trim();
    if mf.is_empty() || !mf.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("min_free_space must be a size like 10G or 500M".into());
    }
    spec.min_free_space = mf.to_string();

    let mut list = load_mergerfs_specs(data_dir);
    if let Some(pos) = list.iter().position(|p| p.id == spec.id) {
        list[pos] = spec.clone();
    } else {
        list.push(spec.clone());
    }
    save_mergerfs_specs(data_dir, &list)?;

    if spec.persist_fstab {
        let existing = std::fs::read_to_string("/etc/fstab").unwrap_or_default();
        let next = upsert_mergerfs_fstab(&existing, &spec, false);
        let _ = std::fs::write("/etc/fstab", next);
    }
    if mount_now {
        mount_mergerfs_pool(data_dir, &spec.id).await?;
    }
    Ok(spec)
}

pub async fn mount_mergerfs_pool(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid_id = validate_pool_id(id)?;
    let spec = load_mergerfs_specs(data_dir)
        .into_iter()
        .find(|p| p.id == valid_id)
        .ok_or_else(|| format!("MergerFS pool '{valid_id}' not found"))?;
    std::fs::create_dir_all(&spec.mountpoint)
        .map_err(|e| format!("failed to create {}: {e}", spec.mountpoint))?;
    let branches = spec.branches.join(":");
    let opts = format!(
        "defaults,allow_other,use_ino,cache.files=partial,dropcacheonclose=true,category.create={},minfreespace={},fsname=mergerfs-{}",
        spec.create_policy, spec.min_free_space, spec.id
    );
    let out = Command::new("mergerfs")
        .args(["-o", &opts, &branches, &spec.mountpoint])
        .output()
        .await
        .map_err(|e| format!("failed to launch mergerfs: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Mounted MergerFS pool '{}' at {}", spec.name, spec.mountpoint))
}

pub async fn unmount_mergerfs_pool(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid_id = validate_pool_id(id)?;
    let spec = load_mergerfs_specs(data_dir)
        .into_iter()
        .find(|p| p.id == valid_id)
        .ok_or_else(|| format!("MergerFS pool '{valid_id}' not found"))?;
    let out = Command::new("umount")
        .arg(&spec.mountpoint)
        .output()
        .await
        .map_err(|e| format!("umount failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Unmounted MergerFS pool '{}'", spec.name))
}

pub async fn delete_mergerfs_pool(data_dir: &Path, id: &str) -> Result<String, String> {
    let valid_id = validate_pool_id(id)?;
    let mut list = load_mergerfs_specs(data_dir);
    let Some(pos) = list.iter().position(|p| p.id == valid_id) else {
        return Err(format!("MergerFS pool '{valid_id}' not found"));
    };
    let spec = list.remove(pos);
    let _ = Command::new("umount").arg(&spec.mountpoint).output().await;
    if let Ok(existing) = std::fs::read_to_string("/etc/fstab") {
        let next = upsert_mergerfs_fstab(&existing, &spec, true);
        let _ = std::fs::write("/etc/fstab", next);
    }
    save_mergerfs_specs(data_dir, &list)?;
    Ok(format!("Deleted MergerFS pool '{}'", spec.name))
}

pub fn save_snapraid_config(data_dir: &Path, cfg: SnapraidConfig) -> Result<String, String> {
    for p in &cfg.parity_files {
        validate_abs_path(p)?;
    }
    for c in &cfg.content_files {
        validate_abs_path(c)?;
    }
    for d in &cfg.data_disks {
        validate_pool_id(&d.name)?;
        validate_abs_path(&d.path)?;
    }
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(snapraid_store_path(data_dir), json).map_err(|e| e.to_string())?;
    let conf = render_snapraid_conf(&cfg);
    if let Err(e) = std::fs::write("/etc/snapraid.conf", &conf) {
        return Err(format!(
            "saved Klyro config, but failed to write /etc/snapraid.conf: {e}"
        ));
    }
    Ok(conf)
}

pub fn spawn_snapraid_action(tasks: TaskHub, action: &str) -> Result<String, String> {
    let act = action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "diff" | "sync" | "scrub" | "status" | "check") {
        return Err(format!(
            "invalid SnapRAID action '{act}' (expected diff, sync, scrub, status, or check)"
        ));
    }
    let task_id = tasks.start_task("snapraid.run", format!("SnapRAID {act}"), &act);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let mut child = match Command::new("snapraid")
            .args(["-c", "/etc/snapraid.conf", &act])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                tasks.finish_task(&tid, false, format!("failed to run snapraid: {e}"));
                return;
            }
        };

        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    tasks.append_log(&tid, line, None);
                }
            }
        }
        match child.wait_with_output().await {
            Ok(out) if out.status.success() || (act == "diff" && out.status.code() == Some(2)) => {
                tasks.finish_task(&tid, true, format!("SnapRAID {act} finished"));
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                tasks.finish_task(
                    &tid,
                    false,
                    if err.is_empty() {
                        format!("SnapRAID {act} failed (exit {:?})", out.status.code())
                    } else {
                        err
                    },
                );
            }
            Err(e) => tasks.finish_task(&tid, false, format!("SnapRAID wait error: {e}")),
        }
    });
    Ok(task_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_mergerfs_fstab_and_snapraid_conf() {
        let spec = MergerfsPoolSpec {
            id: "media".into(),
            name: "Media Pool".into(),
            branches: vec!["/mnt/disk1".into(), "/mnt/disk2".into()],
            mountpoint: "/srv/media".into(),
            create_policy: "epmfs".into(),
            min_free_space: "20G".into(),
            persist_fstab: true,
        };
        let next = upsert_mergerfs_fstab("UUID=abc / ext4 defaults 0 1\n", &spec, false);
        assert!(next.contains("/mnt/disk1:/mnt/disk2 /srv/media fuse.mergerfs"));
        assert!(next.contains("category.create=epmfs"));
        let removed = upsert_mergerfs_fstab(&next, &spec, true);
        assert!(!removed.contains("klyro-mergerfs:media"));

        let cfg = SnapraidConfig {
            parity_files: vec!["/mnt/parity1/snapraid.parity".into(), "/mnt/parity2/snapraid.2-parity".into()],
            content_files: vec!["/var/snapraid/snapraid.content".into(), "/mnt/disk1/snapraid.content".into()],
            data_disks: vec![
                SnapraidDataDisk { name: "d1".into(), path: "/mnt/disk1".into() },
                SnapraidDataDisk { name: "d2".into(), path: "/mnt/disk2".into() },
            ],
            excludes: vec!["/lost+found/".into()],
            autosave_gb: 250,
        };
        let conf = render_snapraid_conf(&cfg);
        assert!(conf.contains("parity /mnt/parity1/snapraid.parity"));
        assert!(conf.contains("2-parity /mnt/parity2/snapraid.2-parity"));
        assert!(conf.contains("data d1 /mnt/disk1"));
        assert!(conf.contains("autosave 250"));
    }
}
