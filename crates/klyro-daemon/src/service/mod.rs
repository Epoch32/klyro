mod grpc;

use crate::system::{
    BackupManager, CloudMountManager, ConsoleManager, DnsFilterManager, FirewallManager,
    LocalSnapshotManager, MetricsHistoryManager, PublishedRoutesManager, RouterManager,
    SyslogReceiverManager, TaskHub, WasmFunctionsManager, WireGuardManager,
};
use crate::workloads::WorkloadSupervisor;
use klyro_auth::AuthState;
use klyro_core::manifest::{OffloadRoute, Provider, Workload, WriteMode};
use klyro_engine_s3::{BucketConfig, HttpS3Backend, ObjectBackend, S3Credentials, S3GatewayState};
use klyro_offload_router::OffloadRouter;
use klyro_raft::{ClusterState, KlyroRaft};
use klyro_sdn::{DnsmasqManager, DnsmasqStatus, SplitDnsZone, WorkloadDnsHost};
use klyro_updater::UpdateManager;
use klyro_vault::Vault;
use klyro_vmm::deterministic_mac;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::warn;

#[derive(Clone)]
pub struct ControlService {
    pub raft: KlyroRaft,
    pub vault: Arc<Vault>,
    pub router: OffloadRouter,
    pub s3_state: S3GatewayState,
    pub dns_zone: SplitDnsZone,
    pub dnsmasq: DnsmasqManager,
    pub dns_filter: DnsFilterManager,
    pub routes: PublishedRoutesManager,
    pub firewall: FirewallManager,
    pub net_router: RouterManager,
    pub backups: BackupManager,
    pub cloud_mounts: CloudMountManager,
    pub snapshots: LocalSnapshotManager,
    pub metrics_history: MetricsHistoryManager,
    pub syslog: SyslogReceiverManager,
    pub wasm_functions: WasmFunctionsManager,
    pub wireguard: WireGuardManager,
    pub updater: UpdateManager,
    pub workloads: WorkloadSupervisor,
    pub auth: AuthState,
    pub tasks: TaskHub,
    pub console: ConsoleManager,
    pub data_dir: PathBuf,
    pub grpc_addr: String,
    pub demo_nodes: u64,
}

impl ControlService {
    /// Returns live Raft cluster members plus any dev-mode `--demo-nodes` peers for UI testing.
    pub fn cluster_members(&self) -> (Option<u64>, Vec<klyro_raft::ClusterMember>) {
        let (leader, mut members) = self.raft.members();
        if self.demo_nodes > 1 {
            let existing: std::collections::BTreeSet<u64> =
                members.iter().map(|m| m.node_id).collect();
            for id in 2..=self.demo_nodes {
                if existing.contains(&id) {
                    continue;
                }
                let rack = ((id - 1) / 40) + 1;
                let host = ((id - 1) % 40) + 10;
                members.push(klyro_raft::ClusterMember {
                    node_id: id,
                    addr: format!("10.20.{rack}.{host}:50051"),
                    is_voter: id <= 5,
                    is_leader: false,
                });
            }
        }
        (leader, members)
    }

    /// Hot-reloads router tables and S3 buckets/SigV4 upstreams from committed Raft state.
    pub fn sync_offload_engines(&self, state: &ClusterState) -> Result<(), String> {
        self.router
            .reload(state.providers.clone(), state.offloads.clone())
            .map_err(|e| e.to_string())?;

        let mut buckets = BTreeMap::new();
        for (route_id, route) in &state.offloads {
            if let OffloadRoute::S3(s3) = route {
                let key_path = format!("routes/{route_id}/s3_keys");
                let local_credentials = state
                    .secrets
                    .get(&key_path)
                    .and_then(|sealed| self.vault.unseal(&key_path, sealed).ok())
                    .and_then(|raw| S3Credentials::parse_vault_bytes(&raw).ok());
                buckets.insert(
                    s3.bucket.clone(),
                    BucketConfig {
                        route_id: route_id.clone(),
                        client_encryption: s3.client_encryption,
                        write_mode: s3
                            .cache
                            .as_ref()
                            .map(|c| c.write_mode)
                            .unwrap_or(WriteMode::WriteBack),
                        local_credentials,
                    },
                );
            }
        }

        let mut backends: BTreeMap<String, Arc<dyn ObjectBackend>> = BTreeMap::new();
        for (prov_id, prov) in &state.providers {
            if let Provider::S3(s3) = prov {
                let secret_path = s3
                    .credentials
                    .as_str()
                    .strip_prefix("vault://")
                    .unwrap_or(s3.credentials.as_str());
                if let Some(sealed) = state.secrets.get(secret_path) {
                    match self
                        .vault
                        .unseal(secret_path, sealed)
                        .map_err(|e| e.to_string())
                        .and_then(|raw| S3Credentials::parse_vault_bytes(&raw).map_err(|e| e.to_string()))
                        .and_then(|creds| {
                            HttpS3Backend::new(
                                &s3.endpoint,
                                &s3.region,
                                creds,
                                s3.force_path_style,
                            )
                            .map_err(|e| e.to_string())
                        }) {
                        Ok(client) => {
                            backends.insert(format!("provider.{prov_id}"), Arc::new(client));
                        }
                        Err(e) => warn!("skipping S3 backend provider.{prov_id}: {e}"),
                    }
                }
            }
        }
        self.s3_state.reload(buckets, backends);
        Ok(())
    }

    fn register_custom_dns_records(&self) {
        for (fqdn, ip_str) in self.dnsmasq.settings().custom_records {
            if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                self.dns_zone.register(fqdn, ip);
            }
        }
    }

    /// Registers workload DNS entries + persistent custom records on the split-DNS zone.
    pub fn sync_workload_dns(&self, state: &ClusterState) {
        for (id, wk) in &state.workloads {
            if let Some(dns) = wk.dns_name() {
                let (ip, _, _) = self.workloads.allocate_ip(id, wk.network().as_str());
                self.dns_zone.register(dns.as_str(), ip);
            }
        }
        self.register_custom_dns_records();
    }

    /// Hot-reloads router tables, S3 buckets/SigV4 upstreams, and split-DNS from committed Raft state.
    pub fn sync_live_engines(&self, state: &ClusterState) -> Result<(), String> {
        self.sync_offload_engines(state)?;
        self.sync_workload_dns(state);
        Ok(())
    }

    /// Collects all workloads with their IPAM IPs, FQDNs, and VM MACs for `dnsmasq` DNS + DHCP.
    pub fn workload_dns_hosts(&self) -> Vec<WorkloadDnsHost> {
        let state = self.raft.state();
        let mut hosts = Vec::with_capacity(state.workloads.len());
        for (id, wk) in &state.workloads {
            if let Ok(plan) = self.workloads.plan(id, wk) {
                let mac = matches!(wk, Workload::Vm(_)).then(|| deterministic_mac(id));
                hosts.push(WorkloadDnsHost {
                    id: id.clone(),
                    ip: plan.ip,
                    fqdn: plan.dns_name,
                    mac,
                });
                for (idx, nic) in plan.extra_nics.into_iter().enumerate() {
                    hosts.push(WorkloadDnsHost {
                        id: format!("{id}-nic{}", idx + 1),
                        ip: nic.ip,
                        fqdn: String::new(),
                        mac: (!nic.mac.is_empty()).then_some(nic.mac),
                    });
                }
            }
        }
        hosts
    }

    /// Writes live workload + custom records to `dnsmasq` (`hosts` & `dhcp-hosts`) and
    /// sends `SIGHUP` (or starts/restarts `dnsmasq` on `nxbr0:53`).
    pub async fn sync_dnsmasq(&self) -> DnsmasqStatus {
        let (extra_subnets, static_leases) = self.net_router.build_dnsmasq_dhcp();
        self.dnsmasq.set_router_dhcp(extra_subnets, static_leases);
        let hosts = self.workload_dns_hosts();
        for h in &hosts {
            if !h.fqdn.is_empty() {
                self.dns_zone.register(&h.fqdn, h.ip);
            }
        }
        self.register_custom_dns_records();
        self.dnsmasq.sync(&hosts).await
    }
}

pub(crate) fn is_valid_secret_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

