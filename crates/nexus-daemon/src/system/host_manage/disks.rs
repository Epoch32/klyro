use super::nvme_ioctl::probe_nvme_smart_ioctl;
use crate::system::TaskHub;
use crate::system::host::resolve_binary;
use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::Path;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct DiskPartitionInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub fstype: String,
    pub mountpoint: String,
    pub label: String,
    pub uuid: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NvmeSmartInfo {
    pub controller: String,
    pub pcie_address: Option<String>,
    pub pcie_link: Option<String>,
    pub firmware: Option<String>,
    pub controller_state: Option<String>,
    pub smart_healthy: Option<bool>,
    pub critical_warning: Option<u64>,
    pub temperature_c: Option<i32>,
    pub percentage_used: Option<u8>,
    pub available_spare: Option<u8>,
    pub available_spare_threshold: Option<u8>,
    pub data_read_bytes: Option<u64>,
    pub data_written_bytes: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostDiskInfo {
    pub name: String,
    pub path: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub transport: String,
    pub rotational: bool,
    pub is_nvme: bool,
    pub size_bytes: u64,
    pub smart_healthy: Option<bool>,
    pub temperature_c: Option<i32>,
    pub wear_pct: Option<u8>,
    pub power_on_hours: Option<u64>,
    pub nvme: Option<NvmeSmartInfo>,
    pub partitions: Vec<DiskPartitionInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostDisksSnapshot {
    pub disks: Vec<HostDiskInfo>,
    pub nvme_cli_installed: bool,
    pub smartctl_installed: bool,
}

fn read_sysfs_trimmed(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Extract controller name (`nvme0`) from a namespace name (`nvme0n1`).
pub fn nvme_controller_for(dev_name: &str) -> Option<String> {
    if !dev_name.starts_with("nvme") {
        return None;
    }
    let idx = dev_name[4..].find('n').map(|i| i + 4);
    let ctrl = match idx {
        Some(i) => &dev_name[..i],
        None => dev_name,
    };
    Some(ctrl.to_string())
}

fn probe_nvme_sysfs(ctrl: &str) -> NvmeSmartInfo {
    let base = Path::new("/sys/class/nvme").join(ctrl);
    let pcie_address = read_sysfs_trimmed(&base.join("address"));
    let firmware = read_sysfs_trimmed(&base.join("firmware_rev"));
    let controller_state = read_sysfs_trimmed(&base.join("state"));
    let speed = read_sysfs_trimmed(&base.join("device/current_link_speed"));
    let width = read_sysfs_trimmed(&base.join("device/current_link_width"));
    let pcie_link = match (speed, width) {
        (Some(sp), Some(w)) => Some(format!("{sp} x{w}")),
        (Some(sp), None) => Some(sp),
        _ => None,
    };

    // Fallback temperature from hwmon if nvme-cli / smartctl isn't installed
    let mut temp_c = None;
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with("hwmon") {
                if let Some(raw) = read_sysfs_trimmed(&entry.path().join("temp1_input")) {
                    if let Ok(milli) = raw.parse::<i32>() {
                        temp_c = Some(milli / 1000);
                        break;
                    }
                }
            }
        }
    }

    NvmeSmartInfo {
        controller: ctrl.to_string(),
        pcie_address,
        pcie_link,
        firmware,
        controller_state,
        temperature_c: temp_c,
        ..Default::default()
    }
}

fn kelvin_or_celsius(raw: i64) -> i32 {
    if raw > 200 {
        (raw - 273) as i32
    } else {
        raw as i32
    }
}

fn json_as_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        .or_else(|| v.get("value").and_then(json_as_u64))
}

/// Merge `nvme smart-log <dev> -o json` fields (v1.x and v2.x) into `NvmeSmartInfo`.
pub fn merge_nvme_cli_json(info: &mut NvmeSmartInfo, raw_json: &str) {
    let Ok(v) = serde_json::from_str::<Value>(raw_json) else {
        return;
    };
    if let Some(cw) = v.get("critical_warning").and_then(json_as_u64) {
        info.critical_warning = Some(cw);
        info.smart_healthy = Some(cw == 0);
    }
    if let Some(t) = v.get("temperature").and_then(Value::as_i64) {
        info.temperature_c = Some(kelvin_or_celsius(t));
    }
    if let Some(u) = v.get("percent_used").and_then(json_as_u64) {
        info.percentage_used = Some(u.min(255) as u8);
    }
    if let Some(sp) = v.get("avail_spare").and_then(json_as_u64) {
        info.available_spare = Some(sp.min(100) as u8);
    }
    if let Some(th) = v.get("spare_thresh").and_then(json_as_u64) {
        info.available_spare_threshold = Some(th.min(100) as u8);
    }
    // NVMe spec: 1 data unit = 1,000 * 512 bytes = 512,000 bytes
    if let Some(r) = v.get("data_units_read").and_then(json_as_u64) {
        info.data_read_bytes = Some(r.saturating_mul(512_000));
    }
    if let Some(w) = v.get("data_units_written").and_then(json_as_u64) {
        info.data_written_bytes = Some(w.saturating_mul(512_000));
    }
    if let Some(h) = v.get("power_on_hours").and_then(json_as_u64) {
        info.power_on_hours = Some(h);
    }
    if let Some(c) = v.get("power_cycles").and_then(json_as_u64) {
        info.power_cycles = Some(c);
    }
    if let Some(us) = v.get("unsafe_shutdowns").and_then(json_as_u64) {
        info.unsafe_shutdowns = Some(us);
    }
    if let Some(me) = v.get("media_errors").and_then(json_as_u64) {
        info.media_errors = Some(me);
    }
}

/// Merge `smartctl -j -H -A <dev>` into NVMe or SATA fields.
pub fn parse_smartctl_json(
    raw_json: &str,
    nvme_opt: Option<&mut NvmeSmartInfo>,
) -> (Option<bool>, Option<i32>, Option<u8>, Option<u64>) {
    let Ok(v) = serde_json::from_str::<Value>(raw_json) else {
        return (None, None, None, None);
    };
    let healthy = v
        .pointer("/smart_status/passed")
        .and_then(Value::as_bool);
    let temp = v
        .pointer("/temperature/current")
        .and_then(Value::as_i64)
        .map(kelvin_or_celsius);
    let poh = v
        .pointer("/power_on_time/hours")
        .and_then(Value::as_u64);
    let mut wear = None;

    if let Some(nlog) = v.get("nvme_smart_health_information_log") {
        if let Some(pu) = nlog.get("percentage_used").and_then(Value::as_u64) {
            wear = Some(pu.min(255) as u8);
        }
        if let Some(nv) = nvme_opt {
            if nv.smart_healthy.is_none() {
                nv.smart_healthy = healthy;
            }
            if nv.temperature_c.is_none() {
                nv.temperature_c = temp;
            }
            if nv.critical_warning.is_none() {
                nv.critical_warning = nlog.get("critical_warning").and_then(Value::as_u64);
            }
            if nv.percentage_used.is_none() {
                nv.percentage_used = wear;
            }
            if nv.available_spare.is_none() {
                nv.available_spare = nlog
                    .get("available_spare")
                    .and_then(Value::as_u64)
                    .map(|x| x.min(100) as u8);
            }
            if nv.available_spare_threshold.is_none() {
                nv.available_spare_threshold = nlog
                    .get("available_spare_threshold")
                    .and_then(Value::as_u64)
                    .map(|x| x.min(100) as u8);
            }
            if nv.data_read_bytes.is_none() {
                nv.data_read_bytes = nlog
                    .get("data_units_read")
                    .and_then(Value::as_u64)
                    .map(|r| r.saturating_mul(512_000));
            }
            if nv.data_written_bytes.is_none() {
                nv.data_written_bytes = nlog
                    .get("data_units_written")
                    .and_then(Value::as_u64)
                    .map(|w| w.saturating_mul(512_000));
            }
            if nv.power_on_hours.is_none() {
                nv.power_on_hours = nlog.get("power_on_hours").and_then(Value::as_u64).or(poh);
            }
            if nv.power_cycles.is_none() {
                nv.power_cycles = nlog.get("power_cycles").and_then(Value::as_u64);
            }
            if nv.unsafe_shutdowns.is_none() {
                nv.unsafe_shutdowns = nlog.get("unsafe_shutdowns").and_then(Value::as_u64);
            }
            if nv.media_errors.is_none() {
                nv.media_errors = nlog.get("media_errors").and_then(Value::as_u64);
            }
        }
    }

    (healthy, temp, wear, poh)
}

fn collect_partitions(node: &Value, out: &mut Vec<DiskPartitionInfo>) {
    let Some(children) = node.get("children").and_then(Value::as_array) else {
        return;
    };
    for child in children {
        let name = child.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let path = child
            .get("path")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("/dev/{name}"));
        let size_bytes = child
            .get("size")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        out.push(DiskPartitionInfo {
            name,
            path,
            size_bytes,
            fstype: child.get("fstype").and_then(Value::as_str).unwrap_or("").to_string(),
            mountpoint: child.get("mountpoint").and_then(Value::as_str).unwrap_or("").to_string(),
            label: child.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
            uuid: child.get("uuid").and_then(Value::as_str).unwrap_or("").to_string(),
        });
        collect_partitions(child, out);
    }
}

pub async fn list_host_disks() -> Result<HostDisksSnapshot, String> {
    let nvme_bin = resolve_binary("nvme");
    let smartctl_bin = resolve_binary("smartctl");
    let nvme_cli = nvme_bin.is_some();
    let smartctl = smartctl_bin.is_some();

    let out = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,ROTA,FSTYPE,MOUNTPOINT,UUID,LABEL,REV",
        ])
        .output()
        .await
        .map_err(|e| format!("lsblk unavailable: {e}"))?;

    let v: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("failed to parse lsblk JSON: {e}"))?;
    let empty = Vec::new();
    let devs = v
        .get("blockdevices")
        .and_then(Value::as_array)
        .unwrap_or(&empty);

    let mut disks = Vec::new();
    for dev in devs {
        let dtype = dev.get("type").and_then(Value::as_str).unwrap_or("");
        if dtype != "disk" {
            continue;
        }
        let name = dev.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        if name.starts_with("loop") || name.starts_with("zram") || name.starts_with("ram") {
            continue;
        }
        let path = dev
            .get("path")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("/dev/{name}"));
        let transport = dev.get("tran").and_then(Value::as_str).unwrap_or("").to_string();
        let is_nvme = transport.eq_ignore_ascii_case("nvme") || name.starts_with("nvme");
        let rotational = dev.get("rota").and_then(Value::as_bool).unwrap_or(false);
        let size_bytes = dev
            .get("size")
            .and_then(|s| s.as_u64().or_else(|| s.as_str().and_then(|t| t.parse().ok())))
            .unwrap_or(0);
        let model = dev.get("model").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let serial = dev.get("serial").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let mut firmware = dev.get("rev").and_then(Value::as_str).unwrap_or("").trim().to_string();

        let mut partitions = Vec::new();
        collect_partitions(dev, &mut partitions);

        let mut nvme_info = if is_nvme {
            let ctrl = nvme_controller_for(&name).unwrap_or_else(|| name.clone());
            let ctrl_dev = format!("/dev/{ctrl}");
            let mut info = probe_nvme_sysfs(&ctrl);
            if firmware.is_empty() {
                if let Some(fw) = &info.firmware {
                    firmware = fw.clone();
                }
            }
            // 1. Direct Linux kernel NVMe Admin Get Log Page (0x02) ioctl — works with zero external tools!
            let got_ioctl = probe_nvme_smart_ioctl(&ctrl_dev, &mut info)
                || probe_nvme_smart_ioctl(&path, &mut info);
            // 2. Fallback to `nvme-cli` if ioctl failed (e.g. non-root / container namespace)
            if !got_ioctl {
                if let Some(ref bin) = nvme_bin {
                    for dev_arg in [&ctrl_dev, &path] {
                        if let Ok(nout) = Command::new(bin)
                            .args(["smart-log", dev_arg, "-o", "json"])
                            .output()
                            .await
                        {
                            if nout.status.success() {
                                merge_nvme_cli_json(&mut info, &String::from_utf8_lossy(&nout.stdout));
                                if info.smart_healthy.is_some() {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Some(info)
        } else {
            None
        };

        let mut smart_healthy = nvme_info.as_ref().and_then(|n| n.smart_healthy);
        let mut temperature_c = nvme_info.as_ref().and_then(|n| n.temperature_c);
        let mut wear_pct = nvme_info.as_ref().and_then(|n| n.percentage_used);
        let mut power_on_hours = nvme_info.as_ref().and_then(|n| n.power_on_hours);

        if let Some(ref bin) = smartctl_bin {
            if !is_nvme || smart_healthy.is_none() || wear_pct.is_none() {
                if let Ok(sout) = Command::new(bin)
                    .args(["-j", "-H", "-A", &path])
                    .output()
                    .await
                {
                    let (h, t, w, p) = parse_smartctl_json(
                        &String::from_utf8_lossy(&sout.stdout),
                        nvme_info.as_mut(),
                    );
                    smart_healthy = smart_healthy.or(h);
                    temperature_c = temperature_c.or(t);
                    wear_pct = wear_pct.or(w);
                    power_on_hours = power_on_hours.or(p);
                }
            }
        }

        disks.push(HostDiskInfo {
            name,
            path,
            model,
            serial,
            firmware,
            transport: if transport.is_empty() && is_nvme {
                "nvme".into()
            } else {
                transport
            },
            rotational,
            is_nvme,
            size_bytes,
            smart_healthy,
            temperature_c,
            wear_pct,
            power_on_hours,
            nvme: nvme_info,
            partitions,
        });
    }

    Ok(HostDisksSnapshot {
        disks,
        nvme_cli_installed: nvme_cli,
        smartctl_installed: smartctl,
    })
}

fn validate_block_device(dev: &str) -> Result<String, String> {
    let trimmed = dev.trim();
    if !trimmed.starts_with("/dev/") || trimmed.contains("..") {
        return Err(format!("invalid block device path '{dev}'"));
    }
    let tail = &trimmed[5..];
    if tail.is_empty()
        || !tail
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
    {
        return Err(format!("invalid block device path '{dev}'"));
    }
    Ok(trimmed.to_string())
}

fn validate_safe_mountpoint(mp: &str) -> Result<String, String> {
    let trimmed = mp.trim().trim_end_matches('/');
    if trimmed.contains("..") || trimmed.is_empty() {
        return Err(format!("invalid mountpoint '{mp}'"));
    }
    let allowed = trimmed.starts_with("/mnt/")
        || trimmed.starts_with("/srv/")
        || trimmed.starts_with("/var/lib/nexus/");
    if !allowed {
        return Err(
            "mountpoint must be under /mnt/, /srv/, or /var/lib/nexus/ for host safety".into(),
        );
    }
    Ok(trimmed.to_string())
}

pub async fn mount_host_device(
    tasks: &TaskHub,
    device: &str,
    mountpoint: &str,
) -> Result<String, String> {
    let dev = validate_block_device(device)?;
    let mp = validate_safe_mountpoint(mountpoint)?;
    tokio::fs::create_dir_all(&mp)
        .await
        .map_err(|e| format!("failed to create {mp}: {e}"))?;
    let out = Command::new("mount")
        .args([&dev, &mp])
        .output()
        .await
        .map_err(|e| format!("mount failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("mount exited with {}", out.status)
        } else {
            err
        });
    }
    let msg = format!("Mounted {dev} at {mp}");
    tasks.record_instant("host.disk", format!("Mount {dev}"), &mp, true, &msg);
    tasks.notify_state_changed("storage");
    Ok(msg)
}

pub async fn unmount_host_path(tasks: &TaskHub, mountpoint: &str) -> Result<String, String> {
    let mp = validate_safe_mountpoint(mountpoint)?;
    let out = Command::new("umount")
        .arg(&mp)
        .output()
        .await
        .map_err(|e| format!("umount failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("umount exited with {}", out.status)
        } else {
            err
        });
    }
    let msg = format!("Unmounted {mp}");
    tasks.record_instant("host.disk", format!("Unmount {mp}"), &mp, true, &msg);
    tasks.notify_state_changed("storage");
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_nvme_controller_and_merges_smart_json() {
        assert_eq!(nvme_controller_for("nvme0n1").as_deref(), Some("nvme0"));
        assert_eq!(nvme_controller_for("nvme12n1").as_deref(), Some("nvme12"));
        assert_eq!(nvme_controller_for("sda"), None);

        let mut info = NvmeSmartInfo {
            controller: "nvme0".into(),
            ..Default::default()
        };
        let sample = r#"{
            "critical_warning": 0,
            "temperature": 312,
            "avail_spare": 100,
            "spare_thresh": 10,
            "percent_used": 4,
            "data_units_read": 2000000,
            "data_units_written": 1500000,
            "power_cycles": 42,
            "power_on_hours": 1820,
            "unsafe_shutdowns": 3,
            "media_errors": 0
        }"#;
        merge_nvme_cli_json(&mut info, sample);
        assert_eq!(info.smart_healthy, Some(true));
        assert_eq!(info.temperature_c, Some(39));
        assert_eq!(info.percentage_used, Some(4));
        assert_eq!(info.available_spare, Some(100));
        assert_eq!(info.data_written_bytes, Some(768_000_000_000));
        assert_eq!(info.power_on_hours, Some(1820));
    }

    #[test]
    fn enforces_safe_mountpoints() {
        assert!(validate_safe_mountpoint("/mnt/nvme-data").is_ok());
        assert!(validate_safe_mountpoint("/srv/storage").is_ok());
        assert!(validate_safe_mountpoint("/").is_err());
        assert!(validate_safe_mountpoint("/etc/shadow").is_err());
        assert!(validate_safe_mountpoint("/mnt/../etc").is_err());
    }
}
