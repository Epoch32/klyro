mod alert_evaluator;
pub use klyro_observatory::alerts;
pub(crate) mod backups;
pub(crate) mod cloud_mounts;
mod console;
pub use klyro_db as db;
mod db_reaper;
pub(crate) mod dns_filter;
mod firewall;
pub use klyro_games as games;
pub use klyro_host_ops as host_manage;
pub use klyro_host_ops::{
    HostInterfaceInfo, HostServiceInfo, HostSnapshot, StoragePoolInfo, SystemEvent, TaskHub,
    TaskProgress, TaskRecord, curl_json_post, host, host_services, now_unix_ms,
    probe_host_interfaces, probe_storage_pools, progress, tasks,
};
pub(crate) mod images;
pub(crate) mod ingress;
mod installer;
mod installer_apps;
mod installer_caddy;
pub(crate) mod microseg;
pub use klyro_nas as nas;
pub use klyro_observatory as observatory;
pub use klyro_party as party;
pub(crate) mod registry;
pub(crate) mod reincarnate;
pub(crate) mod remote;
pub(crate) mod router;
mod routes;
pub(crate) mod routes_tls;
pub(crate) mod sandboxes;
pub(crate) mod sd_notify;
pub(crate) mod sleep_guardian;
pub(crate) mod snapshots;
pub(crate) mod wake_packet;
mod ups_guardian;
pub(crate) mod wallboard;
pub(crate) mod storage_meter;
pub(crate) mod wasm_functions;
pub(crate) mod wireguard;

pub use alerts::AlertManager;
pub use alert_evaluator::spawn_alert_evaluator;
pub use backups::BackupManager;
pub use backups::engine::spawn_backup_scheduler;
pub use cloud_mounts::CloudMountManager;
pub use console::{ConsoleEvent, ConsoleManager, ConsoleSessionInfo, CreateConsoleRequest};
pub use db_reaper::spawn_db_branch_reaper;
pub use dns_filter::DnsFilterManager;
pub use microseg::{MicrosegManager, spawn_microseg_monitor};
pub use nas::replication::spawn_replication_scheduler;
pub use ups_guardian::{spawn_ups_guardian, sync_nut_upsmon};
pub use observatory::{MetricsHistoryManager, SyslogReceiverManager};
pub use klyro_party::PartyManager;
pub use remote::ddns::spawn_ddns_scheduler;
pub use sandboxes::{SandboxManager, spawn_sandbox_reaper};
pub use sd_notify::{notify_ready, notify_stopping, spawn_watchdog_task};
pub use sleep_guardian::spawn_sleep_guardian;
pub use snapshots::{LocalSnapshotManager, spawn_boot_orchestrator};
pub use wake_packet::spawn_wake_packet_guardian;
pub use storage_meter::{sample_route_storage, spawn_storage_meter, storage_rate_for_route};
pub use wasm_functions::WasmFunctionsManager;
pub use wireguard::WireGuardManager;
pub use firewall::{FirewallManager, FirewallRule, PortForwardRule};
pub use images::{CatalogImage, LocalImageInfo, catalog_templates, scan_local_images, spawn_image_pull};
pub use ingress::spawn_embedded_ingress;
pub use installer::spawn_component_install;
pub use router::RouterManager;
pub use routes::{CaddyRoutesStatus, PublishedRoute, PublishedRoutesManager};
pub use routes_tls::{
    CLOUDFLARE_VAULT_PATH, Dns01TlsConfig, Dns01TlsStatus, control_host_service,
};
