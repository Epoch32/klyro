pub(crate) mod alerts;
pub(crate) mod authelia;
pub(crate) mod backups;
pub(crate) mod cloud_mounts;
mod console;
pub(crate) mod dns_filter;
mod firewall;
pub(crate) mod games;
pub(crate) mod host;
pub(crate) mod host_manage;
mod host_services;
pub(crate) mod images;
mod installer;
mod installer_apps;
mod installer_caddy;
pub(crate) mod microseg;
pub(crate) mod nas;
pub(crate) mod observatory;
pub(crate) mod party;
pub(crate) mod progress;
pub(crate) mod registry;
pub(crate) mod reincarnate;
pub(crate) mod remote;
pub(crate) mod router;
mod routes;
pub(crate) mod routes_tls;
pub(crate) mod sandboxes;
pub(crate) mod sleep_guardian;
pub(crate) mod snapshots;
pub(crate) mod sso;
pub(crate) mod wake_packet;
pub(crate) mod wallboard;
pub(crate) mod storage_meter;
mod tasks;
pub(crate) mod wasm_functions;
pub(crate) mod wireguard;

pub use alerts::AlertManager;
pub use alerts::evaluator::spawn_alert_evaluator;
pub use backups::BackupManager;
pub use backups::engine::spawn_backup_scheduler;
pub use cloud_mounts::CloudMountManager;
pub use console::{ConsoleEvent, ConsoleManager, ConsoleSessionInfo, CreateConsoleRequest};
pub use dns_filter::DnsFilterManager;
pub use microseg::{MicrosegManager, spawn_microseg_monitor};
pub use nas::replication::spawn_replication_scheduler;
pub use observatory::ups::spawn_ups_guardian;
pub use observatory::{MetricsHistoryManager, SyslogReceiverManager};
pub use party::PartyManager;
pub use remote::ddns::spawn_ddns_scheduler;
pub use sandboxes::{SandboxManager, spawn_sandbox_reaper};
pub use sleep_guardian::spawn_sleep_guardian;
pub use snapshots::{LocalSnapshotManager, spawn_boot_orchestrator};
pub use wake_packet::spawn_wake_packet_guardian;
pub use storage_meter::{sample_route_storage, spawn_storage_meter, storage_rate_for_route};
pub use wasm_functions::WasmFunctionsManager;
pub use wireguard::WireGuardManager;
pub use firewall::{FirewallManager, FirewallRule, PortForwardRule};
pub use host::{
    HostInterfaceInfo, HostServiceInfo, HostSnapshot, StoragePoolInfo, probe_host_interfaces,
    probe_storage_pools,
};
pub use images::{CatalogImage, LocalImageInfo, catalog_templates, scan_local_images, spawn_image_pull};
pub use installer::spawn_component_install;
pub use router::RouterManager;
pub use routes::{CaddyRoutesStatus, PublishedRoute, PublishedRoutesManager};
pub use routes_tls::{CLOUDFLARE_VAULT_PATH, Dns01TlsConfig, Dns01TlsStatus};
pub use sso::{configure_sso_files_and_start, control_host_service};
pub use tasks::{SystemEvent, TaskHub, TaskProgress, TaskRecord};

use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Runs an HTTP(S) JSON POST via `curl`, passing the body over stdin so secrets never appear in `ps`.
pub(crate) async fn curl_json_post(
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
