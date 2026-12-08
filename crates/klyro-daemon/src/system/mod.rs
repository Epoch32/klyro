pub(crate) mod authelia;
pub(crate) mod backups;
pub(crate) mod cloud_mounts;
mod console;
pub(crate) mod dns_filter;
mod firewall;
pub(crate) mod games;
pub(crate) mod host;
pub(crate) mod host_manage;
pub(crate) mod images;
mod installer;
mod installer_caddy;
pub(crate) mod nas;
pub(crate) mod observatory;
pub(crate) mod progress;
pub(crate) mod registry;
pub(crate) mod reincarnate;
pub(crate) mod remote;
pub(crate) mod router;
mod routes;
pub(crate) mod routes_tls;
pub(crate) mod snapshots;
pub(crate) mod sso;
pub(crate) mod storage_meter;
mod tasks;
pub(crate) mod wasm_functions;
pub(crate) mod wireguard;

pub use backups::BackupManager;
pub use backups::engine::spawn_backup_scheduler;
pub use cloud_mounts::CloudMountManager;
pub use console::{ConsoleEvent, ConsoleManager, ConsoleSessionInfo, CreateConsoleRequest};
pub use dns_filter::DnsFilterManager;
pub use nas::replication::spawn_replication_scheduler;
pub use observatory::ups::spawn_ups_guardian;
pub use observatory::{MetricsHistoryManager, SyslogReceiverManager};
pub use remote::ddns::spawn_ddns_scheduler;
pub use snapshots::{LocalSnapshotManager, spawn_boot_orchestrator};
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
