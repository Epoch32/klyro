use crate::system::TaskHub;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskFormatRequest {
    pub device: String,
    pub filesystem: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub wipe_partition_table: bool,
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub persist_fstab: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskIoEntry {
    pub name: String,
    pub read_bytes_per_sec: f64,
    pub write_bytes_per_sec: f64,
    pub read_iops: f64,
    pub write_iops: f64,
    pub io_in_progress: u64,
    pub util_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskIoSnapshot {
    pub sample_interval_ms: u64,
    pub disks: Vec<DiskIoEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmartSelfTestEntry {
    pub num: u32,
    pub test_type: String,
    pub status: String,
    pub remaining_pct: u8,
    pub lifetime_hours: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SmartSelfTestLog {
    pub device: String,
    pub in_progress: bool,
    pub remaining_pct: Option<u8>,
    pub entries: Vec<SmartSelfTestEntry>,
}

#[derive(Debug, Clone, Copy)]
pub struct RawDiskStat {
    pub reads_completed: u64,
    pub sectors_read: u64,
    pub writes_completed: u64,
    pub sectors_written: u64,
    pub io_in_progress: u64,
    pub io_time_ms: u64,
}

struct PrevIoState {
    at: Instant,
    stats: HashMap<String, RawDiskStat>,
}

static PREV_IO: OnceLock<Mutex<Option<PrevIoState>>> = OnceLock::new();

pub fn validate_block_device(raw: &str) -> Result<String, String> {
    let dev = raw.trim();
    if !dev.starts_with("/dev/") || dev.len() < 7 || dev.contains("..") {
        return Err(format!("invalid block device path '{dev}'"));
    }
    let tail = &dev[5..];
    if tail.is_empty()
        || !tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
    {
        return Err(format!("unsafe device path '{dev}'"));
    }
    Ok(dev.to_string())
}

pub fn validate_filesystem(raw: &str) -> Result<String, String> {
    let fs = raw.trim().to_ascii_lowercase();
    match fs.as_str() {
        "ext4" | "xfs" | "btrfs" | "exfat" => Ok(fs),
        _ => Err(format!(
            "unsupported filesystem '{fs}' (expected ext4, xfs, btrfs, or exfat)"
        )),
    }
}

pub fn validate_fs_label(raw: &str) -> Result<String, String> {
    let label = raw.trim();
    if label.is_empty() {
        return Ok(String::new());
    }
    if label.len() > 16
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(
            "label must be 1-16 chars of letters, digits, '-' or '_'".to_string(),
        );
    }
    Ok(label.to_string())
}

pub fn validate_managed_mountpoint(raw: &str) -> Result<String, String> {
    let mp = raw.trim();
    if mp.is_empty() {
        return Ok(String::new());
    }
    let allowed = mp.starts_with("/mnt/")
        || mp.starts_with("/srv/")
        || mp.starts_with("/var/lib/klyro/");
    if !allowed
        || mp.contains("..")
        || !mp
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'))
    {
        return Err(format!(
            "mountpoint '{mp}' must be under /mnt/, /srv/, or /var/lib/klyro/"
        ));
    }
    Ok(mp.trim_end_matches('/').to_string())
}

pub fn is_whole_disk_path(dev: &str) -> bool {
    let name = dev.strip_prefix("/dev/").unwrap_or(dev);
    if name.starts_with("mapper/") {
        return false;
    }
    if name.starts_with("nvme") || name.starts_with("mmcblk") || name.starts_with("loop") {
        return !name.contains('p')
            || name
                .rsplit_once('p')
                .map(|(_, suffix)| !suffix.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(true);
    }
    !name
        .chars()
        .last()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
}

pub fn first_partition_path(dev: &str) -> String {
    let name = dev.strip_prefix("/dev/").unwrap_or(dev);
    if name
        .chars()
        .last()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
    {
        format!("{dev}p1")
    } else {
        format!("{dev}1")
    }
}

pub fn upsert_fstab_line(existing: &str, uuid: &str, mountpoint: &str, fstype: &str) -> String {
    let marker = format!("# klyro-managed:{mountpoint}");
    let new_line = format!(
        "UUID={uuid} {mountpoint} {fstype} defaults,nofail,noatime 0 2 {marker}"
    );
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed.contains(&marker) {
                return false;
            }
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            !(cols.len() >= 2 && cols[1] == mountpoint && trimmed.contains("# klyro-managed"))
        })
        .map(String::from)
        .collect();
    lines.push(new_line);
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub async fn probe_device_uuid(dev: &str) -> Option<String> {
    let out = Command::new("blkid")
        .args(["-s", "UUID", "-o", "value", dev])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!val.is_empty()).then_some(val)
}

pub async fn is_device_or_child_mounted(dev: &str) -> Result<bool, String> {
    let out = Command::new("lsblk")
        .args(["-n", "-o", "MOUNTPOINT", dev])
        .output()
        .await
        .map_err(|e| format!("lsblk failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(stdout.lines().any(|l| !l.trim().is_empty()))
}

pub fn mkfs_command_args(fs: &str, label: &str, target: &str) -> (String, Vec<String>) {
    let mut args = Vec::new();
    let bin = match fs {
        "ext4" => {
            args.push("-F".to_string());
            if !label.is_empty() {
                args.extend(["-L".to_string(), label.to_string()]);
            }
            "mkfs.ext4"
        }
        "xfs" => {
            args.push("-f".to_string());
            if !label.is_empty() {
                args.extend(["-L".to_string(), label.to_string()]);
            }
            "mkfs.xfs"
        }
        "btrfs" => {
            args.push("-f".to_string());
            if !label.is_empty() {
                args.extend(["-L".to_string(), label.to_string()]);
            }
            "mkfs.btrfs"
        }
        _ => {
            if !label.is_empty() {
                args.extend(["-n".to_string(), label.to_string()]);
            }
            "mkfs.exfat"
        }
    };
    args.push(target.to_string());
    (bin.to_string(), args)
}

async fn run_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .await
        .map_err(|e| format!("failed to run {bin}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

pub async fn persist_fstab_entry(dev: &str, mountpoint: &str, fstype: &str) -> Result<(), String> {
    let uuid = probe_device_uuid(dev)
        .await
        .ok_or_else(|| format!("could not read UUID for {dev}"))?;
    let existing = std::fs::read_to_string("/etc/fstab").unwrap_or_default();
    let updated = upsert_fstab_line(&existing, &uuid, mountpoint, fstype);
    std::fs::write("/etc/fstab", updated)
        .map_err(|e| format!("failed to write /etc/fstab: {e}"))?;
    Ok(())
}

/// Formats a disk or partition asynchronously via TaskHub with safety guards.
pub async fn spawn_format_disk(tasks: TaskHub, req: DiskFormatRequest) -> Result<String, String> {
    let dev = validate_block_device(&req.device)?;
    let fs = validate_filesystem(&req.filesystem)?;
    let label = validate_fs_label(&req.label)?;
    let mountpoint = validate_managed_mountpoint(&req.mountpoint)?;

    if !Path::new(&dev).exists() {
        return Err(format!("block device '{dev}' not found"));
    }
    if is_device_or_child_mounted(&dev).await? {
        return Err(format!(
            "refusing to format '{dev}': device or one of its partitions is currently mounted"
        ));
    }

    let task_id = tasks.start_task("disk.format", format!("Format {dev} as {fs}"), &dev);
    let tid = task_id.clone();

    tokio::spawn(async move {
        let result: Result<String, String> = async {
            let target_dev = if req.wipe_partition_table && is_whole_disk_path(&dev) {
                tasks.append_log(&tid, format!("Wiping signatures on {dev}…"), Some(15));
                let _ = run_cmd("wipefs", &["-a", &dev]).await;
                tasks.append_log(&tid, format!("Creating GPT partition table on {dev}…"), Some(30));
                if run_cmd("sgdisk", &["-Z", "-n", "1:0:0", "-t", "1:8300", &dev])
                    .await
                    .is_err()
                {
                    run_cmd("parted", &["-s", &dev, "mklabel", "gpt", "mkpart", "primary", "0%", "100%"])
                        .await?;
                }
                let _ = run_cmd("partprobe", &[&dev]).await;
                let _ = run_cmd("udevadm", &["settle", "--timeout=5"]).await;
                first_partition_path(&dev)
            } else {
                dev.clone()
            };

            let (mkfs_bin, mkfs_args) = mkfs_command_args(&fs, &label, &target_dev);
            tasks.append_log(
                &tid,
                format!("Running {mkfs_bin} {}…", mkfs_args.join(" ")),
                Some(60),
            );
            let arg_refs: Vec<&str> = mkfs_args.iter().map(String::as_str).collect();
            run_cmd(&mkfs_bin, &arg_refs).await?;
            let _ = run_cmd("udevadm", &["settle", "--timeout=5"]).await;

            if !mountpoint.is_empty() {
                tasks.append_log(&tid, format!("Mounting {target_dev} at {mountpoint}…"), Some(85));
                std::fs::create_dir_all(&mountpoint)
                    .map_err(|e| format!("failed to create {mountpoint}: {e}"))?;
                run_cmd("mount", &[&target_dev, &mountpoint]).await?;
                if req.persist_fstab {
                    persist_fstab_entry(&target_dev, &mountpoint, &fs).await?;
                    tasks.append_log(&tid, format!("Persisted {mountpoint} in /etc/fstab"), Some(95));
                }
            }
            Ok(format!("Formatted {target_dev} as {fs}"))
        }
        .await;

        match result {
            Ok(msg) => tasks.finish_task(&tid, true, msg),
            Err(err) => tasks.finish_task(&tid, false, err),
        }
    });

    Ok(task_id)
}

pub fn parse_proc_diskstats(content: &str) -> HashMap<String, RawDiskStat> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 14 {
            continue;
        }
        let name = cols[2];
        if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
            continue;
        }
        if !is_whole_disk_path(name) && !name.starts_with("dm-") {
            continue;
        }
        let parse_u64 = |idx: usize| cols[idx].parse::<u64>().unwrap_or(0);
        map.insert(
            name.to_string(),
            RawDiskStat {
                reads_completed: parse_u64(3),
                sectors_read: parse_u64(5),
                writes_completed: parse_u64(7),
                sectors_written: parse_u64(9),
                io_in_progress: parse_u64(11),
                io_time_ms: parse_u64(12),
            },
        );
    }
    map
}

pub fn compute_disk_io_deltas(
    prev: &HashMap<String, RawDiskStat>,
    curr: &HashMap<String, RawDiskStat>,
    dt_secs: f64,
) -> Vec<DiskIoEntry> {
    let dt = dt_secs.max(0.05);
    let mut out = Vec::new();
    for (name, now) in curr {
        let entry = if let Some(old) = prev.get(name) {
            let dr = now.reads_completed.saturating_sub(old.reads_completed) as f64;
            let dw = now.writes_completed.saturating_sub(old.writes_completed) as f64;
            let sr = now.sectors_read.saturating_sub(old.sectors_read) as f64;
            let sw = now.sectors_written.saturating_sub(old.sectors_written) as f64;
            let io_ms = now.io_time_ms.saturating_sub(old.io_time_ms) as f64;
            DiskIoEntry {
                name: name.clone(),
                read_bytes_per_sec: (sr * 512.0) / dt,
                write_bytes_per_sec: (sw * 512.0) / dt,
                read_iops: dr / dt,
                write_iops: dw / dt,
                io_in_progress: now.io_in_progress,
                util_pct: ((io_ms / (dt * 1000.0)) * 100.0).clamp(0.0, 100.0),
            }
        } else {
            DiskIoEntry {
                name: name.clone(),
                read_bytes_per_sec: 0.0,
                write_bytes_per_sec: 0.0,
                read_iops: 0.0,
                write_iops: 0.0,
                io_in_progress: now.io_in_progress,
                util_pct: 0.0,
            }
        };
        out.push(entry);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn read_disk_io_stats() -> DiskIoSnapshot {
    let raw = std::fs::read_to_string("/proc/diskstats").unwrap_or_default();
    let curr = parse_proc_diskstats(&raw);
    let now = Instant::now();
    let lock = PREV_IO.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (interval_ms, disks) = if let Some(prev) = guard.as_ref() {
        let dt = now.duration_since(prev.at);
        let ms = dt.as_millis() as u64;
        (ms, compute_disk_io_deltas(&prev.stats, &curr, dt.as_secs_f64()))
    } else {
        (0, compute_disk_io_deltas(&HashMap::new(), &curr, 1.0))
    };
    *guard = Some(PrevIoState { at: now, stats: curr });
    DiskIoSnapshot {
        sample_interval_ms: interval_ms,
        disks,
    }
}

pub async fn trigger_smart_selftest(device: &str, mode: &str) -> Result<String, String> {
    let dev = validate_block_device(device)?;
    let kind = match mode.trim().to_ascii_lowercase().as_str() {
        "short" => "short",
        "long" | "extended" => "long",
        other => return Err(format!("invalid SMART test mode '{other}' (use short or long)")),
    };
    if run_cmd("smartctl", &["-t", kind, &dev]).await.is_ok() {
        return Ok(format!("Started SMART {kind} self-test on {dev}"));
    }
    // NVMe fallback via nvme-cli
    let code = if kind == "short" { "1" } else { "2" };
    run_cmd("nvme", &["device-self-test", &dev, "-s", code]).await?;
    Ok(format!("Started NVMe {kind} self-test on {dev}"))
}

pub async fn read_smart_selftest_log(device: &str) -> Result<SmartSelfTestLog, String> {
    let dev = validate_block_device(device)?;
    let out = Command::new("smartctl")
        .args(["-j", "-l", "selftest", "-c", &dev])
        .output()
        .await
        .map_err(|e| format!("smartctl unavailable: {e}"))?;
    let raw = String::from_utf8_lossy(&out.stdout);
    let json: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("failed to parse smartctl JSON: {e}"))?;

    let mut entries = Vec::new();
    if let Some(table) = json
        .pointer("/ata_smart_self_test_log/standard/table")
        .and_then(|v| v.as_array())
    {
        for (idx, row) in table.iter().enumerate() {
            entries.push(SmartSelfTestEntry {
                num: (idx + 1) as u32,
                test_type: row
                    .pointer("/type/string")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                status: row
                    .pointer("/status/string")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                remaining_pct: row
                    .pointer("/status/remaining_percent")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u8,
                lifetime_hours: row
                    .get("lifetime_hours")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            });
        }
    } else if let Some(table) = json
        .pointer("/nvme_self_test_log/table")
        .and_then(|v| v.as_array())
    {
        for (idx, row) in table.iter().enumerate() {
            entries.push(SmartSelfTestEntry {
                num: (idx + 1) as u32,
                test_type: row
                    .pointer("/self_test_code/string")
                    .and_then(|v| v.as_str())
                    .unwrap_or("nvme")
                    .to_string(),
                status: row
                    .pointer("/self_test_result/string")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                remaining_pct: 0,
                lifetime_hours: row
                    .get("power_on_hours")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            });
        }
    }

    let remaining = json
        .pointer("/ata_smart_data/self_test/status/remaining_percent")
        .and_then(|v| v.as_u64())
        .map(|v| v as u8)
        .or_else(|| {
            json.pointer("/nvme_self_test_log/current_self_test_completion_percent")
                .and_then(|v| v.as_u64())
                .map(|pct| 100u8.saturating_sub(pct as u8))
        });
    let in_progress = remaining.map(|r| r > 0).unwrap_or(false);

    Ok(SmartSelfTestLog {
        device: dev,
        in_progress,
        remaining_pct: remaining,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_devices_filesystems_and_paths() {
        assert!(validate_block_device("/dev/nvme0n1").is_ok());
        assert!(validate_block_device("/dev/sdb1").is_ok());
        assert!(validate_block_device("/etc/passwd").is_err());
        assert!(validate_block_device("/dev/sda;rm").is_err());
        assert!(is_whole_disk_path("/dev/sda"));
        assert!(!is_whole_disk_path("/dev/sda1"));
        assert!(is_whole_disk_path("/dev/nvme0n1"));
        assert!(!is_whole_disk_path("/dev/nvme0n1p1"));
        assert_eq!(first_partition_path("/dev/sda"), "/dev/sda1");
        assert_eq!(first_partition_path("/dev/nvme0n1"), "/dev/nvme0n1p1");
        assert!(validate_filesystem("ext4").is_ok());
        assert!(validate_filesystem("ntfs").is_err());
        assert!(validate_fs_label("media_pool").is_ok());
        assert!(validate_fs_label("bad label!").is_err());
        assert!(validate_managed_mountpoint("/mnt/nas01").is_ok());
        assert!(validate_managed_mountpoint("/etc/evil").is_err());
    }

    #[test]
    fn fstab_upsert_replaces_existing_managed_entry() {
        let base = "UUID=root / ext4 defaults 0 1\nUUID=old /mnt/data ext4 defaults 0 2 # klyro-managed:/mnt/data\n";
        let next = upsert_fstab_line(base, "new-uuid-123", "/mnt/data", "xfs");
        assert!(next.contains("UUID=root / ext4"));
        assert!(!next.contains("UUID=old"));
        assert!(next.contains("UUID=new-uuid-123 /mnt/data xfs defaults,nofail,noatime 0 2 # klyro-managed:/mnt/data"));
    }

    #[test]
    fn parses_proc_diskstats_and_computes_io_deltas() {
        let sample1 = " 259 0 nvme0n1 100 0 2000 10 50 0 1000 5 1 100 10\n 259 1 nvme0n1p1 100 0 2000 10 50 0 1000 5 0 50 10\n";
        let sample2 = " 259 0 nvme0n1 200 0 6096 20 100 0 3048 15 2 600 20\n 259 1 nvme0n1p1 200 0 6096 20 100 0 3048 15 0 50 10\n";
        let s1 = parse_proc_diskstats(sample1);
        let s2 = parse_proc_diskstats(sample2);
        assert!(s1.contains_key("nvme0n1"));
        assert!(!s1.contains_key("nvme0n1p1"));
        let deltas = compute_disk_io_deltas(&s1, &s2, 2.0);
        assert_eq!(deltas.len(), 1);
        let d = &deltas[0];
        assert!((d.read_iops - 50.0).abs() < 0.01);
        assert!((d.write_iops - 25.0).abs() < 0.01);
        assert!((d.read_bytes_per_sec - (4096.0 * 512.0 / 2.0)).abs() < 0.1);
        assert!((d.util_pct - 25.0).abs() < 0.1);
    }
}
