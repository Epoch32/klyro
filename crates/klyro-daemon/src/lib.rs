pub mod http_api;
pub mod service;
pub mod system;
pub mod workloads;

pub use http_api::build_http_router;

use anyhow::Result;
use axum::Router;
use klyro_auth::{AuthState, GuestPassManager, OidcConfig};
use klyro_engine_media::{MediaOriginState, TranscodeDispatcher, build_media_router};
use klyro_engine_s3::{DiskLruCache, S3GatewayState, build_s3_router};
use klyro_offload_router::{HealthTracker, OffloadRouter};
use klyro_proto::api::klyro_control_server::KlyroControlServer;
use klyro_raft::KlyroRaft;
use klyro_sdn::{DnsmasqManager, SplitDnsZone};
use klyro_telemetry::{SpendLedger, TelemetryHandle};
use klyro_updater::{DEFAULT_SOURCES_PATH, SnapshotBackend, UpdateManager};
use klyro_vault::{ClusterCa, MasterKeyStore, generate_ephemeral_subkey};
use klyro_wasm_host::{PluginLimits, WasmPluginHost};
use service::ControlService;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tonic::transport::{Certificate, ClientTlsConfig, Identity, Server, ServerTlsConfig};
use workloads::WorkloadSupervisor;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub node_id: u64,
    pub data_dir: PathBuf,
    pub grpc_listen: SocketAddr,
    pub insecure: bool,
    pub bootstrap_self: bool,
    pub demo_nodes: u64,
}

pub struct PkiFiles {
    pub ca_cert_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
    pub client_cert_pem: String,
    pub client_key_pem: String,
}

/// Ensures Cluster Root CA, server mTLS cert, and default `klyroctl` client cert exist on disk.
pub fn ensure_pki(pki_dir: &Path, node_id: u64) -> Result<PkiFiles> {
    let ca = ClusterCa::load_or_create(pki_dir, "klyro")?;
    let srv_cert = pki_dir.join("server.crt");
    let srv_key = pki_dir.join("server.key");
    let (server_cert_pem, server_key_pem) =
        match (std::fs::read_to_string(&srv_cert), std::fs::read_to_string(&srv_key)) {
            (Ok(c), Ok(k)) => (c, k),
            _ => {
                let issued = ca.issue_server_cert(
                    &format!("klyrod-node-{node_id}"),
                    vec!["localhost".into(), "127.0.0.1".into()],
                )?;
                issued.write_to(&srv_cert, &srv_key)?;
                (issued.cert_pem, issued.key_pem)
            }
        };

    let cli_cert = pki_dir.join("client.crt");
    let cli_key = pki_dir.join("client.key");
    let (client_cert_pem, client_key_pem) =
        match (std::fs::read_to_string(&cli_cert), std::fs::read_to_string(&cli_key)) {
            (Ok(c), Ok(k)) => (c, k),
            _ => {
                let issued = ca.issue_client_cert("klyroctl-admin")?;
                issued.write_to(&cli_cert, &cli_key)?;
                (issued.cert_pem, issued.key_pem)
            }
        };

    Ok(PkiFiles {
        ca_cert_pem: ca.cert_pem(),
        server_cert_pem,
        server_key_pem,
        client_cert_pem,
        client_key_pem,
    })
}

pub async fn init_control_service(cfg: &DaemonConfig) -> Result<(ControlService, Option<PkiFiles>)> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    std::fs::create_dir_all(&cfg.data_dir)?;
    let keystore = Arc::new(MasterKeyStore::new(&cfg.data_dir));
    let (vault_inner, maybe_session_subkey) = keystore.load_on_boot(!cfg.insecure)?;
    let vault = Arc::new(vault_inner);
    let session_subkey = maybe_session_subkey.unwrap_or_else(generate_ephemeral_subkey);
    if vault.is_sealed() {
        tracing::warn!(
            "Klyro Vault started SEALED (Sealed Boot enabled) — unlock in Settings or via `klyroctl vault unseal`"
        );
    }

    let pki = if cfg.insecure {
        None
    } else {
        Some(ensure_pki(&cfg.data_dir.join("pki"), cfg.node_id)?)
    };

    let raft_client_tls = pki.as_ref().map(|p| {
        ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(&p.ca_cert_pem))
            .identity(Identity::from_pem(&p.client_cert_pem, &p.client_key_pem))
    });

    let raft = KlyroRaft::open_with_options(
        cfg.node_id,
        cfg.grpc_listen.to_string(),
        &cfg.data_dir.join("state.redb"),
        cfg.bootstrap_self,
        raft_client_tls,
    )
    .await?;

    let telemetry = TelemetryHandle::spawn(std::time::Duration::from_secs(1), "/");
    let wasm_host = Arc::new(WasmPluginHost::new(PluginLimits::default())?);
    let ledger = SpendLedger::open(cfg.data_dir.join("spend-ledger.json"));
    let router = OffloadRouter::new(telemetry, ledger, HealthTracker::default())
        .with_plugin_host(wasm_host);
    let cache = DiskLruCache::new(cfg.data_dir.join("s3-cache"), 256 * 1024 * 1024)?;
    let s3_state = S3GatewayState::new(
        router.clone(),
        vault.clone(),
        cache,
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let sdn_gateway = Ipv4Addr::new(10, 88, 0, 1);
    let dns_zone = SplitDnsZone::new(sdn_gateway);
    let dnsmasq = DnsmasqManager::new(&cfg.data_dir, "nxbr0", sdn_gateway, 24);
    let dns_filter = system::DnsFilterManager::new(&cfg.data_dir);
    let routes = system::PublishedRoutesManager::new(&cfg.data_dir);
    let firewall = system::FirewallManager::new(&cfg.data_dir);
    let microseg = system::MicrosegManager::open(&cfg.data_dir);
    let net_router = system::RouterManager::new(&cfg.data_dir);
    let backups = system::BackupManager::new(&cfg.data_dir);
    let sandboxes = system::SandboxManager::open(&cfg.data_dir);
    let cloud_mounts = system::CloudMountManager::open(&cfg.data_dir);
    let snapshots = system::LocalSnapshotManager::new(&cfg.data_dir);
    let metrics_history = system::MetricsHistoryManager::new(&cfg.data_dir);
    let syslog = system::SyslogReceiverManager::new(&cfg.data_dir);
    let wasm_functions = system::WasmFunctionsManager::new(&cfg.data_dir);
    let alerts = system::AlertManager::open(&cfg.data_dir, vault.clone());
    let wireguard = system::WireGuardManager::open(&cfg.data_dir);
    let passes = GuestPassManager::open(&cfg.data_dir, vault.clone());
    let party = system::PartyManager::open(&cfg.data_dir, vault.clone(), passes.clone());
    let sources_path = std::env::var_os("KLYRO_APT_SOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOURCES_PATH));
    let updater = UpdateManager::new(sources_path, SnapshotBackend::detect_host());
    let console = system::ConsoleManager::new();
    let workloads = WorkloadSupervisor::new(&cfg.data_dir, console.clone());
    workloads.sync_vlan_bridges(&net_router.config().vlans);
    {
        let (extra_subnets, static_leases) = net_router.build_dnsmasq_dhcp();
        dnsmasq.set_router_dhcp(extra_subnets, static_leases);
    }
    let oidc_cfg = OidcConfig::from_env();
    // Loopback-only `:8080` stays in local bootstrap admin mode until OIDC is configured via
    // Settings -> Appliance Stack -> Configure & Start HTTPS + SSO (`/etc/klyro/oidc.env`).
    let enforce_auth = !cfg.insecure && oidc_cfg.is_some();
    let auth = AuthState::open(&cfg.data_dir, &session_subkey, oidc_cfg, enforce_auth);

    let svc = ControlService {
        raft,
        vault,
        keystore,
        router,
        s3_state,
        dns_zone,
        dnsmasq,
        dns_filter,
        routes,
        firewall,
        microseg,
        net_router,
        backups,
        sandboxes,
        cloud_mounts,
        snapshots,
        metrics_history,
        syslog,
        alerts,
        wasm_functions,
        wireguard,
        party,
        updater,
        workloads,
        auth,
        rbac: klyro_rbac::RbacManager::open(&cfg.data_dir),
        passes,
        tasks: system::TaskHub::new(),
        console,
        data_dir: cfg.data_dir.clone(),
        grpc_addr: cfg.grpc_listen.to_string(),
        demo_nodes: if cfg.insecure { cfg.demo_nodes } else { 0 },
    };
    svc.sync_live_engines(&svc.raft.state())
        .map_err(anyhow::Error::msg)?;
    let boot_svc = svc.clone();
    tokio::spawn(async move {
        boot_svc.firewall.reconcile_on_boot().await;
        if boot_svc.net_router.has_active_config() {
            boot_svc.net_router.reconcile_on_boot().await;
            let _ = boot_svc.sync_dnsmasq().await;
        }
        let ms_cfg = boot_svc.microseg.config();
        if ms_cfg.mode != system::microseg::MicrosegMode::Off || !ms_cfg.quarantined.is_empty() {
            let _ = system::microseg::reconcile_microseg(&boot_svc).await;
        }
        boot_svc.sync_sleeping_routes().await;
    });

    Ok((svc, pki))
}

pub fn build_live_s3_router(svc: &ControlService) -> Router {
    build_s3_router(svc.s3_state.clone())
}

pub fn build_live_media_router(svc: &ControlService) -> Router {
    let dispatcher = Arc::new(TranscodeDispatcher::new(
        svc.router.clone(),
        None,
        "/usr/bin/ffmpeg",
    ));
    build_media_router(MediaOriginState::new(dispatcher, None))
}

pub fn grpc_server_builder(pki: Option<&PkiFiles>) -> Result<Server> {
    let mut builder = Server::builder();
    if let Some(p) = pki {
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(&p.server_cert_pem, &p.server_key_pem))
            .client_ca_root(Certificate::from_pem(&p.ca_cert_pem));
        builder = builder.tls_config(tls)?;
    }
    Ok(builder)
}

pub fn control_server(svc: ControlService) -> KlyroControlServer<ControlService> {
    KlyroControlServer::new(svc)
}

