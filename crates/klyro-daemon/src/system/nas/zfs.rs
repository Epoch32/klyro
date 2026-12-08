use crate::system::TaskHub;
use crate::system::host_manage::disk_ops::{is_device_or_child_mounted, validate_block_device};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct ZfsVdevRow {
    pub name: String,
    pub state: String,
    pub read_errors: u64,
    pub write_errors: u64,
    pub cksum_errors: u64,
    pub depth: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZfsPoolInfo {
    pub name: String,
    pub size_bytes: u64,
    pub alloc_bytes: u64,
    pub free_bytes: u64,
    pub capacity_pct: u8,
    pub frag_pct: Option<u8>,
    pub dedup: String,
    pub health: String,
    pub scan_summary: String,
    pub vdevs: Vec<ZfsVdevRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZfsDatasetInfo {
    pub name: String,
    pub kind: String,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    pub refer_bytes: u64,
    pub mountpoint: String,
    pub compression: String,
    pub quota_bytes: u64,
    pub volsize_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZfsSnapshotInfo {
    pub name: String,
    pub dataset: String,
    pub snap_name: String,
    pub used_bytes: u64,
    pub refer_bytes: u64,
    pub created_unix: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZfsOverview {
    pub zfs_installed: bool,
    pub pools: Vec<ZfsPoolInfo>,
    pub datasets: Vec<ZfsDatasetInfo>,
    pub snapshots: Vec<ZfsSnapshotInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateZpoolRequest {
    pub name: String,
    pub layout: String,
    pub devices: Vec<String>,
    #[serde(default = "default_ashift")]
    pub ashift: u8,
    #[serde(default = "default_zstd")]
    pub compression: String,
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub force: bool,
}

fn default_ashift() -> u8 {
    12
}

fn default_zstd() -> String {
    "zstd".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateDatasetRequest {
    pub name: String,
    #[serde(default = "default_fs")]
    pub kind: String,
    #[serde(default = "default_zstd")]
    pub compression: String,
    #[serde(default)]
    pub quota: String,
    #[serde(default)]
    pub volsize: String,
    #[serde(default = "klyro_core::default_true")]
    pub sparse: bool,
    #[serde(default)]
    pub mountpoint: String,
}

fn default_fs() -> String {
    "filesystem".to_string()
}


pub fn validate_zfs_name(raw: &str, allow_slash: bool, allow_at: bool) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 160 || s.starts_with('/') || s.ends_with('/') || s.contains("..") {
        return Err(format!("invalid ZFS identifier '{s}'"));
    }
    if !s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'-' | b'.' | b':')
            || (allow_slash && b == b'/')
            || (allow_at && b == b'@')
    }) {
        return Err(format!("unsafe characters in ZFS identifier '{s}'"));
    }
    Ok(s.to_string())
}

pub fn validate_zfs_size_expr(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        return Ok(String::new());
    }
    if s.len() > 20 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
        return Err(format!("invalid size expression '{s}' (e.g. 50G, 2T)"));
    }
    Ok(s.to_string())
}

pub fn validate_zfs_compression(raw: &str) -> Result<String, String> {
    let c = raw.trim().to_ascii_lowercase();
    match c.as_str() {
        "off" | "on" | "lz4" | "zstd" | "zstd-fast" | "gzip" | "zle" => Ok(c),
        _ => Err(format!("unsupported compression '{c}'")),
    }
}

pub fn zfs_tools_installed() -> bool {
    crate::system::host::binary_exists("zpool")
}

fn parse_u64_dash(s: &str) -> u64 {
    s.trim().trim_end_matches('%').parse::<u64>().unwrap_or(0)
}

pub fn parse_zpool_list(stdout: &str) -> Vec<ZfsPoolInfo> {
    let mut pools = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 8 {
            continue;
        }
        let frag = cols[4].trim().trim_end_matches('%').parse::<u8>().ok();
        pools.push(ZfsPoolInfo {
            name: cols[0].trim().to_string(),
            size_bytes: parse_u64_dash(cols[1]),
            alloc_bytes: parse_u64_dash(cols[2]),
            free_bytes: parse_u64_dash(cols[3]),
            frag_pct: frag,
            capacity_pct: parse_u64_dash(cols[5]).min(100) as u8,
            dedup: cols[6].trim().to_string(),
            health: cols[7].trim().to_string(),
            scan_summary: String::new(),
            vdevs: Vec::new(),
        });
    }
    pools
}

pub fn parse_zpool_status(stdout: &str) -> (String, Vec<ZfsVdevRow>) {
    let mut scan = String::new();
    let mut in_config = false;
    let mut vdevs = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("scan:") {
            scan = rest.trim().to_string();
            continue;
        }
        if trimmed == "config:" {
            in_config = true;
            continue;
        }
        if in_config {
            if trimmed.starts_with("errors:") {
                break;
            }
            if trimmed.is_empty() || trimmed.starts_with("NAME") {
                continue;
            }
            let leading_spaces = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 2 {
                let state = cols[1].to_string();
                let r = cols.get(2).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                let w = cols.get(3).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                let c = cols.get(4).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                let depth = if leading_spaces <= 2 {
                    0
                } else if leading_spaces <= 4 {
                    1
                } else {
                    2
                };
                vdevs.push(ZfsVdevRow {
                    name: cols[0].to_string(),
                    state,
                    read_errors: r,
                    write_errors: w,
                    cksum_errors: c,
                    depth,
                });
            }
        }
    }
    (scan, vdevs)
}

pub fn parse_zfs_datasets(stdout: &str) -> Vec<ZfsDatasetInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 9 {
            continue;
        }
        out.push(ZfsDatasetInfo {
            name: cols[0].trim().to_string(),
            kind: cols[1].trim().to_string(),
            used_bytes: parse_u64_dash(cols[2]),
            avail_bytes: parse_u64_dash(cols[3]),
            refer_bytes: parse_u64_dash(cols[4]),
            mountpoint: cols[5].trim().to_string(),
            compression: cols[6].trim().to_string(),
            quota_bytes: parse_u64_dash(cols[7]),
            volsize_bytes: parse_u64_dash(cols[8]),
        });
    }
    out
}

pub fn parse_zfs_snapshots(stdout: &str) -> Vec<ZfsSnapshotInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let full = cols[0].trim().to_string();
        let (dataset, snap_name) = full
            .split_once('@')
            .map(|(d, s)| (d.to_string(), s.to_string()))
            .unwrap_or_else(|| (full.clone(), String::new()));
        out.push(ZfsSnapshotInfo {
            name: full,
            dataset,
            snap_name,
            used_bytes: parse_u64_dash(cols[1]),
            refer_bytes: parse_u64_dash(cols[2]),
            created_unix: parse_u64_dash(cols[3]),
        });
    }
    out
}

async fn run_zfs_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .await
        .map_err(|e| format!("failed to run {bin}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() {
            stdout.trim().to_string()
        } else {
            stderr
        });
    }
    Ok(stdout)
}

pub async fn inspect_zfs_overview() -> ZfsOverview {
    if !zfs_tools_installed() {
        return ZfsOverview {
            zfs_installed: false,
            pools: Vec::new(),
            datasets: Vec::new(),
            snapshots: Vec::new(),
        };
    }

    let (pools_res, datasets_res, snapshots_res) = tokio::join!(
        run_zfs_cmd(
            "zpool",
            &["list", "-Hp", "-o", "name,size,alloc,free,frag,cap,dedup,health"],
        ),
        run_zfs_cmd(
            "zfs",
            &[
                "list",
                "-Hp",
                "-t",
                "filesystem,volume",
                "-o",
                "name,type,used,avail,refer,mountpoint,compression,quota,volsize",
            ],
        ),
        run_zfs_cmd(
            "zfs",
            &["list", "-Hp", "-t", "snapshot", "-o", "name,used,refer,creation"],
        ),
    );

    let mut pools = pools_res.map(|s| parse_zpool_list(&s)).unwrap_or_default();
    let datasets = datasets_res
        .map(|s| parse_zfs_datasets(&s))
        .unwrap_or_default();
    let snapshots = snapshots_res
        .map(|s| parse_zfs_snapshots(&s))
        .unwrap_or_default();

    let mut status_tasks = tokio::task::JoinSet::new();
    for (idx, pool) in pools.iter().enumerate() {
        let name = pool.name.clone();
        status_tasks.spawn(async move {
            let parsed = run_zfs_cmd("zpool", &["status", "-P", &name])
                .await
                .ok()
                .map(|status_txt| parse_zpool_status(&status_txt));
            (idx, parsed)
        });
    }
    while let Some(res) = status_tasks.join_next().await {
        if let Ok((idx, Some((scan, vdevs)))) = res
            && let Some(pool) = pools.get_mut(idx)
        {
            pool.scan_summary = scan;
            pool.vdevs = vdevs;
        }
    }

    ZfsOverview {
        zfs_installed: true,
        pools,
        datasets,
        snapshots,
    }
}

pub async fn spawn_create_zpool(tasks: TaskHub, req: CreateZpoolRequest) -> Result<String, String> {
    let name = validate_zfs_name(&req.name, false, false)?;
    let comp = validate_zfs_compression(&req.compression)?;
    let layout = req.layout.trim().to_ascii_lowercase();
    let min_devs = match layout.as_str() {
        "stripe" => 1,
        "mirror" => 2,
        "raidz" | "raidz1" => 3,
        "raidz2" => 4,
        "raidz3" => 5,
        _ => return Err(format!("invalid RAID layout '{layout}'")),
    };
    if req.devices.len() < min_devs {
        return Err(format!(
            "layout '{layout}' requires at least {min_devs} device(s)"
        ));
    }
    let mut devs = Vec::with_capacity(req.devices.len());
    for d in &req.devices {
        let valid = validate_block_device(d)?;
        if !Path::new(&valid).exists() {
            return Err(format!("block device '{valid}' does not exist"));
        }
        if is_device_or_child_mounted(&valid).await? {
            return Err(format!("refusing to use mounted device '{valid}'"));
        }
        devs.push(valid);
    }

    let ashift = req.ashift.clamp(9, 13);
    let task_id = tasks.start_task("zfs.pool.create", format!("Create ZFS pool '{name}' ({layout})"), &name);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let mut args: Vec<String> = vec!["create".into()];
        if req.force {
            args.push("-f".into());
        }
        args.extend([
            "-o".into(),
            format!("ashift={ashift}"),
            "-O".into(),
            format!("compression={comp}"),
            "-O".into(),
            "atime=off".into(),
            "-O".into(),
            "xattr=sa".into(),
        ]);
        if !req.mountpoint.trim().is_empty() {
            args.extend(["-m".into(), req.mountpoint.trim().to_string()]);
        }
        args.push(name.clone());
        if layout != "stripe" {
            args.push(layout.clone());
        }
        args.extend(devs);

        tasks.append_log(&tid, format!("$ zpool {}", args.join(" ")), Some(30));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        match run_zfs_cmd("zpool", &refs).await {
            Ok(_) => tasks.finish_task(&tid, true, format!("Created ZFS pool '{name}'")),
            Err(e) => tasks.finish_task(&tid, false, e),
        }
    });

    Ok(task_id)
}

pub async fn destroy_zpool(pool: &str) -> Result<String, String> {
    let name = validate_zfs_name(pool, false, false)?;
    run_zfs_cmd("zpool", &["destroy", &name]).await?;
    Ok(format!("Destroyed ZFS pool '{name}'"))
}

pub async fn scrub_zpool(pool: &str, stop: bool) -> Result<String, String> {
    let name = validate_zfs_name(pool, false, false)?;
    if stop {
        run_zfs_cmd("zpool", &["scrub", "-s", &name]).await?;
        Ok(format!("Stopped scrub on '{name}'"))
    } else {
        run_zfs_cmd("zpool", &["scrub", &name]).await?;
        Ok(format!("Started scrub on '{name}'"))
    }
}

pub async fn create_zfs_dataset(req: CreateDatasetRequest) -> Result<String, String> {
    let name = validate_zfs_name(&req.name, true, false)?;
    let comp = validate_zfs_compression(&req.compression)?;
    let mut args: Vec<String> = vec!["create".into()];

    if req.kind.eq_ignore_ascii_case("volume") {
        let volsize = validate_zfs_size_expr(&req.volsize)?;
        if volsize.is_empty() {
            return Err("volsize (e.g. 50G) is required for a ZFS volume (zvol)".into());
        }
        if req.sparse {
            args.push("-s".into());
        }
        args.extend(["-V".into(), volsize, "-o".into(), format!("compression={comp}")]);
    } else {
        args.extend(["-o".into(), format!("compression={comp}")]);
        let quota = validate_zfs_size_expr(&req.quota)?;
        if !quota.is_empty() {
            args.extend(["-o".into(), format!("quota={quota}")]);
        }
        if !req.mountpoint.trim().is_empty() {
            args.extend(["-o".into(), format!("mountpoint={}", req.mountpoint.trim())]);
        }
    }
    args.push(name.clone());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_zfs_cmd("zfs", &refs).await?;
    Ok(format!("Created ZFS {} '{name}'", req.kind))
}

pub async fn destroy_zfs_dataset(name: &str) -> Result<String, String> {
    let valid = validate_zfs_name(name, true, false)?;
    run_zfs_cmd("zfs", &["destroy", "-r", &valid]).await?;
    Ok(format!("Destroyed dataset '{valid}'"))
}

pub async fn create_zfs_snapshot(dataset: &str, snap_name: &str) -> Result<String, String> {
    let ds = validate_zfs_name(dataset, true, false)?;
    let sn = validate_zfs_name(snap_name, false, false)?;
    let full = format!("{ds}@{sn}");
    run_zfs_cmd("zfs", &["snapshot", &full]).await?;
    Ok(format!("Created snapshot '{full}'"))
}

pub async fn rollback_zfs_snapshot(full_snap: &str) -> Result<String, String> {
    let valid = validate_zfs_name(full_snap, true, true)?;
    if !valid.contains('@') {
        return Err("snapshot name must be in dataset@snap format".into());
    }
    run_zfs_cmd("zfs", &["rollback", "-r", &valid]).await?;
    Ok(format!("Rolled back to '{valid}'"))
}

pub async fn clone_zfs_snapshot(full_snap: &str, target_dataset: &str) -> Result<String, String> {
    let snap = validate_zfs_name(full_snap, true, true)?;
    let target = validate_zfs_name(target_dataset, true, false)?;
    run_zfs_cmd("zfs", &["clone", &snap, &target]).await?;
    Ok(format!("Cloned '{snap}' -> '{target}'"))
}

pub async fn destroy_zfs_snapshot(full_snap: &str) -> Result<String, String> {
    let valid = validate_zfs_name(full_snap, true, true)?;
    run_zfs_cmd("zfs", &["destroy", &valid]).await?;
    Ok(format!("Deleted snapshot '{valid}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_zpool_list_and_status() {
        let list = "tank\t4000000000000\t1200000000000\t2800000000000\t12%\t30\t1.00x\tONLINE\n";
        let pools = parse_zpool_list(list);
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0].name, "tank");
        assert_eq!(pools[0].capacity_pct, 30);
        assert_eq!(pools[0].frag_pct, Some(12));

        let status = r#"  pool: tank
 state: ONLINE
  scan: scrub repaired 0B in 01:12:04 with 0 errors on Sun Dec  6 04:00:00 2026
config:

	NAME             STATE     READ WRITE CKSUM
	tank             ONLINE       0     0     0
	  mirror-0       ONLINE       0     0     0
	    /dev/sda     ONLINE       0     0     0
	    /dev/sdb     ONLINE       0     0     0

errors: No known data errors
"#;
        let (scan, vdevs) = parse_zpool_status(status);
        assert!(scan.contains("scrub repaired 0B"));
        assert_eq!(vdevs.len(), 4);
        assert_eq!(vdevs[2].name, "/dev/sda");
        assert_eq!(vdevs[2].depth, 2);
    }

    #[test]
    fn parses_datasets_and_snapshots() {
        let ds = "tank/media\tfilesystem\t500000\t900000\t500000\t/tank/media\tzstd\t0\t-\ntank/vm0\tvolume\t100000\t900000\t100000\t-\tlz4\t-\t53687091200\n";
        let rows = parse_zfs_datasets(ds);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].compression, "zstd");
        assert_eq!(rows[1].kind, "volume");
        assert_eq!(rows[1].volsize_bytes, 53_687_091_200);

        let snaps = parse_zfs_snapshots("tank/media@daily-1\t4096\t500000\t1733500000\n");
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].dataset, "tank/media");
        assert_eq!(snaps[0].snap_name, "daily-1");
    }
}
