//! Transient `systemd` unit supervision and cgroups v2 accounting for VMs,
//! `virtiofsd` sidecars, and `rclone` FUSE cloud mounts.

use std::fs;
use std::path::Path;
use tokio::process::Command;

pub const WORKLOADS_SLICE: &str = "klyro-workloads.slice";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// True only when running as root on a Linux host booted with systemd and `systemd-run`.
pub fn systemd_transient_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        (unsafe { libc::geteuid() == 0 })
            && Path::new("/run/systemd/system").is_dir()
            && crate::system::host::resolve_binary("systemd-run").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn sanitize_unit_fragment(raw: &str) -> String {
    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "default".to_string()
    } else {
        sanitized
    }
}

pub fn vm_scope_unit(id: &str) -> String {
    format!("klyro-vm-{}.scope", sanitize_unit_fragment(id))
}

pub fn virtiofs_scope_unit(id: &str, idx: usize) -> String {
    format!("klyro-virtiofs-{}-{idx}.scope", sanitize_unit_fragment(id))
}

pub fn mount_service_unit(route_id: &str) -> String {
    format!("klyro-mount-{}.service", sanitize_unit_fragment(route_id))
}

/// Returns the cgroups v2 limit properties shared between `systemd-run` and `systemctl set-property`.
pub fn vm_cgroup_properties(vcpus: u32, memory_bytes: u64) -> [String; 3] {
    let cpu_quota = format!("{}%", vcpus.max(1).saturating_mul(100));
    let mem_high = memory_bytes.saturating_add(256 * 1024 * 1024);
    let mem_max = memory_bytes.saturating_add((memory_bytes / 4).max(512 * 1024 * 1024));
    [
        format!("CPUQuota={cpu_quota}"),
        format!("MemoryHigh={mem_high}"),
        format!("MemoryMax={mem_max}"),
    ]
}

/// Builds the `systemctl set-property --runtime` argument list for updating a running VM scope.
pub fn vm_set_property_args(id: &str, vcpus: u32, memory_bytes: u64) -> Vec<String> {
    let props = vm_cgroup_properties(vcpus, memory_bytes);
    vec![
        "set-property".to_string(),
        "--runtime".to_string(),
        vm_scope_unit(id),
        props[0].clone(),
        props[1].clone(),
        props[2].clone(),
    ]
}

/// Live-updates cgroups v2 CPU/memory limits on an active VM scope without restarting the VM.
pub async fn update_live_vm_cgroup_limits(
    id: &str,
    vcpus: u32,
    memory_bytes: u64,
) -> Result<bool, String> {
    if !systemd_transient_available() {
        return Ok(false);
    }
    let unit = vm_scope_unit(id);
    let active = Command::new("systemctl")
        .args(["is-active", "--quiet", &unit])
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false);
    if !active {
        return Ok(false);
    }
    let out = Command::new("systemctl")
        .args(vm_set_property_args(id, vcpus, memory_bytes))
        .output()
        .await
        .map_err(|e| format!("failed to run systemctl set-property on '{unit}': {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "systemctl set-property failed for '{unit}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(true)
}

/// Builds the `systemd-run` argument list for a VM transient scope with cgroups v2 limits.
pub fn vm_scope_args(
    id: &str,
    vcpus: u32,
    memory_bytes: u64,
    binary: &str,
    args: &[String],
) -> Vec<String> {
    let props = vm_cgroup_properties(vcpus, memory_bytes);
    let mut out = vec![
        "--scope".to_string(),
        "--quiet".to_string(),
        format!("--slice={WORKLOADS_SLICE}"),
        format!("--unit={}", vm_scope_unit(id)),
        format!("--description=Klyro VM {id}"),
        format!("--property={}", props[0]),
        format!("--property={}", props[1]),
        format!("--property={}", props[2]),
        "--property=IOWeight=100".to_string(),
        "--property=TasksMax=4096".to_string(),
        "--".to_string(),
        binary.to_string(),
    ];
    out.extend(args.iter().cloned());
    out
}

/// Builds a command that runs a VM hypervisor inside a transient `systemd` scope when available.
pub fn build_vm_command(
    id: &str,
    vcpus: u32,
    memory_bytes: u64,
    binary: &str,
    args: &[String],
) -> Command {
    if systemd_transient_available() {
        let mut cmd = Command::new("systemd-run");
        cmd.args(vm_scope_args(id, vcpus, memory_bytes, binary, args));
        cmd
    } else {
        let mut cmd = Command::new(binary);
        cmd.args(args);
        cmd
    }
}

/// Builds a command that runs a `virtiofsd` sidecar inside a transient `systemd` scope when available.
pub fn build_virtiofs_command(id: &str, idx: usize, binary: &Path, args: &[&str]) -> Command {
    if systemd_transient_available() {
        let mut cmd = Command::new("systemd-run");
        cmd.args([
            "--scope".to_string(),
            "--quiet".to_string(),
            format!("--slice={WORKLOADS_SLICE}"),
            format!("--unit={}", virtiofs_scope_unit(id, idx)),
            "--".to_string(),
            binary.display().to_string(),
        ]);
        cmd.args(args);
        cmd
    } else {
        let mut cmd = Command::new(binary);
        cmd.args(args);
        cmd
    }
}

/// Stops (or force-kills) a transient systemd unit and resets any failed state.
pub async fn stop_systemd_unit(unit: &str, force: bool) {
    if !systemd_transient_available() {
        return;
    }
    if force {
        let _ = Command::new("systemctl")
            .args(["kill", "-s", "SIGKILL", unit])
            .status()
            .await;
    }
    let _ = Command::new("systemctl")
        .args(["stop", unit])
        .status()
        .await;
    let _ = Command::new("systemctl")
        .args(["reset-failed", unit])
        .status()
        .await;
}

/// Reads the `MainPID` reported by systemd for an active service unit.
pub async fn query_systemd_main_pid(unit: &str) -> Option<u32> {
    if !systemd_transient_available() {
        return None;
    }
    let out = Command::new("systemctl")
        .args(["show", "-p", "MainPID", "--value", unit])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CgroupV2Sample {
    pub cpu_usage_usec: u64,
    pub memory_current: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
}

/// Parses `usage_usec <N>` from a cgroups v2 `cpu.stat` file.
pub fn parse_cgroup_cpu_stat_usec(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("usage_usec") {
            return parts.next()?.parse::<u64>().ok();
        }
    }
    None
}

/// Sums `rbytes=<N>` and `wbytes=<N>` across all block devices in a cgroups v2 `io.stat` file.
pub fn parse_cgroup_io_stat_bytes(raw: &str) -> (u64, u64) {
    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    for line in raw.lines() {
        for tok in line.split_whitespace().skip(1) {
            if let Some(val) = tok.strip_prefix("rbytes=")
                && let Ok(n) = val.parse::<u64>()
            {
                read_bytes = read_bytes.saturating_add(n);
            } else if let Some(val) = tok.strip_prefix("wbytes=")
                && let Ok(n) = val.parse::<u64>()
            {
                write_bytes = write_bytes.saturating_add(n);
            }
        }
    }
    (read_bytes, write_bytes)
}

/// Reads O(1) CPU, memory, and I/O counters for a VM scope from cgroups v2.
pub fn read_vm_cgroup_v2(id: &str) -> Option<CgroupV2Sample> {
    let base = Path::new(CGROUP_ROOT)
        .join(WORKLOADS_SLICE)
        .join(vm_scope_unit(id));
    if !base.is_dir() {
        return None;
    }
    let cpu_raw = fs::read_to_string(base.join("cpu.stat")).ok()?;
    let cpu_usage_usec = parse_cgroup_cpu_stat_usec(&cpu_raw)?;
    let memory_current = fs::read_to_string(base.join("memory.current"))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let (io_read_bytes, io_write_bytes) = fs::read_to_string(base.join("io.stat"))
        .map(|s| parse_cgroup_io_stat_bytes(&s))
        .unwrap_or((0, 0));
    Some(CgroupV2Sample {
        cpu_usage_usec,
        memory_current,
        io_read_bytes,
        io_write_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_systemd_unit_names() {
        assert_eq!(vm_scope_unit("web/app:01"), "klyro-vm-web-app-01.scope");
        assert_eq!(
            virtiofs_scope_unit("db prod", 2),
            "klyro-virtiofs-db-prod-2.scope"
        );
        assert_eq!(
            mount_service_unit("r2/backups"),
            "klyro-mount-r2-backups.service"
        );
    }

    #[test]
    fn builds_vm_scope_args_with_cpu_and_memory_limits() {
        let mem = 1024 * 1024 * 1024; // 1 GiB
        let extra = vec!["-m".into(), "1024M".into()];
        let args = vm_scope_args("vm1", 4, mem, "qemu-system-x86_64", &extra);
        assert!(args.contains(&"--scope".to_string()));
        assert!(args.contains(&"--quiet".to_string()));
        assert!(!args.iter().any(|a| a.contains("OOMScoreAdjust")));
        assert!(args.contains(&"--slice=klyro-workloads.slice".to_string()));
        assert!(args.contains(&"--unit=klyro-vm-vm1.scope".to_string()));
        assert!(args.contains(&"--property=CPUQuota=400%".to_string()));
        assert!(args.contains(&format!("--property=MemoryHigh={}", mem + 256 * 1024 * 1024)));
        assert!(args.contains(&format!("--property=MemoryMax={}", mem + 512 * 1024 * 1024)));
        assert_eq!(&args[args.len() - 4..], &["--", "qemu-system-x86_64", "-m", "1024M"]);

        // 4 GiB VM gets 25% overhead (1 GiB) rather than 512 MiB floor
        let mem4 = 4 * 1024 * 1024 * 1024;
        let args4 = vm_scope_args("vm4", 0, mem4, "ch", &[]);
        assert!(args4.contains(&"--property=CPUQuota=100%".to_string()));
        assert!(args4.contains(&format!("--property=MemoryMax={}", mem4 + mem4 / 4)));
    }

    #[test]
    fn parses_cgroup_v2_cpu_and_io_stats() {
        let cpu = "nr_periods 10\nnr_throttled 0\nusage_usec 1234567\nuser_usec 1000000\n";
        assert_eq!(parse_cgroup_cpu_stat_usec(cpu), Some(1_234_567));
        assert_eq!(parse_cgroup_cpu_stat_usec("user_usec 1\n"), None);

        let io = "8:0 rbytes=1024 wbytes=2048 rios=2 wios=3\n259:0 rbytes=512 wbytes=4096\n";
        assert_eq!(parse_cgroup_io_stat_bytes(io), (1536, 6144));
    }

    #[test]
    fn builds_runtime_set_property_args_for_live_cgroup_updates() {
        let mem = 2 * 1024 * 1024 * 1024;
        let args = vm_set_property_args("web/01", 6, mem);
        assert_eq!(
            args,
            vec![
                "set-property",
                "--runtime",
                "klyro-vm-web-01.scope",
                "CPUQuota=600%",
                &format!("MemoryHigh={}", mem + 256 * 1024 * 1024),
                &format!("MemoryMax={}", mem + mem / 4),
            ]
        );
    }
}
