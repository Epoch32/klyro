pub mod disk_luks;
pub mod disk_ops;
pub mod disks;
pub mod host;
pub mod host_services;
pub mod logs;
mod nvme_ioctl;
pub mod packages;
pub mod pci;
pub mod processes;
pub mod progress;
pub mod services;
pub mod tasks;

pub use disks::{list_host_disks, mount_host_device, unmount_host_path};
pub use host::{
    HostInterfaceInfo, HostServiceInfo, HostSnapshot, StoragePoolInfo, binary_exists,
    probe_host_interfaces, probe_storage_pools, read_hostname, resolve_binary, systemd_active,
    systemd_last_log,
};
pub use logs::{
    HostJournalQuery, build_journalctl_args, parse_journal_json_line, query_host_journal,
};
pub use packages::{
    list_host_packages, spawn_apt_manage, spawn_apt_refresh, spawn_apt_upgrade,
};
pub use pci::{list_host_pci_devices, set_pci_vfio_binding, validate_pci_address};
pub use processes::{list_host_processes, signal_host_process, trigger_host_power};
pub use services::{control_systemd_unit, list_systemd_services, unit_journal_logs};
pub use tasks::{SystemEvent, TaskHub, TaskProgress, TaskRecord};

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Checks whether `mount_path` appears as an active mountpoint inside `/proc/mounts` contents.
pub fn is_path_mounted(proc_mounts: &str, mount_path: &str) -> bool {
    let target = mount_path.trim_end_matches('/');
    proc_mounts.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _dev = parts.next();
        let mnt = parts.next().unwrap_or("").trim_end_matches('/');
        mnt == target && !target.is_empty()
    })
}

/// Runs an HTTP(S) JSON POST via `curl`, passing the body over stdin so secrets never appear in `ps`.
pub async fn curl_json_post(
    url: &str,
    bearer_token: Option<&str>,
    body: &serde_json::Value,
    insecure_tls: bool,
    connect_timeout_secs: u64,
    max_time_secs: u64,
    label: &str,
) -> Result<serde_json::Value, String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command;

    let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut args = vec![
        if insecure_tls { "-kfsS" } else { "-fsS" }.to_string(),
        "--connect-timeout".into(),
        connect_timeout_secs.to_string(),
        "--max-time".into(),
        max_time_secs.to_string(),
        "-X".into(),
        "POST".into(),
        "-H".into(),
        "Content-Type: application/json".into(),
    ];
    if let Some(tok) = bearer_token {
        args.push("-H".into());
        args.push(format!("Authorization: Bearer {tok}"));
    }
    args.extend(["--data-binary".into(), "@-".into(), url.to_string()]);

    let mut child = Command::new("curl")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "{label} request failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if out.stdout.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid {label} JSON response: {e}"))
}
