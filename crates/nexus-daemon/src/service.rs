use crate::system::{ConsoleManager, TaskHub};
use crate::workloads::{WorkloadSummary, WorkloadSupervisor};
use nexus_auth::AuthState;
use nexus_core::manifest::{OffloadRoute, Provider, WriteMode};
use nexus_core::validate::{ConfigBundle, Severity};
use nexus_engine_s3::{BucketConfig, HttpS3Backend, ObjectBackend, S3Credentials, S3GatewayState};
use nexus_offload_router::OffloadRouter;
use nexus_proto::api::nexus_control_server::NexusControl;
use nexus_proto::api::{
    ApplyRequest, ApplyResponse, ApplyUpdatesRequest, ApplyUpdatesResponse, CheckUpdatesRequest,
    CheckUpdatesResponse, ClusterNodeInfo, DeleteSecretRequest, DeleteSecretResponse,
    DiagnosticMessage, GetWorkloadLogsRequest, GetWorkloadLogsResponse, InspectWorkloadRequest,
    InspectWorkloadResponse, JoinClusterRequest, JoinClusterResponse, ListClusterNodesRequest,
    ListClusterNodesResponse, ListResourcesRequest, ListResourcesResponse, ListSecretsRequest,
    ListSecretsResponse, ListSnapshotsRequest, ListSnapshotsResponse, ListWorkloadsRequest,
    ListWorkloadsResponse, PendingPackageInfo, PutSecretRequest, PutSecretResponse,
    RestartWorkloadRequest, RollbackUpdateRequest, RollbackUpdateResponse,
    SetUpdateChannelRequest, SetUpdateChannelResponse, SnapshotRecord, StartWorkloadRequest,
    StatusRequest, StatusResponse, StopWorkloadRequest, WorkloadActionResponse, WorkloadInfo,
};
use nexus_raft::{ClusterState, NexusRaft, StateCommand, StateResponse};
use nexus_sdn::SplitDnsZone;
use nexus_updater::{ApplyOptions, QuorumContext, UpdateChannel, UpdateManager, UpdaterError};
use nexus_vault::Vault;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tonic::{Request, Response, Status};
use tracing::warn;

#[derive(Clone)]
pub struct ControlService {
    pub raft: NexusRaft,
    pub vault: Arc<Vault>,
    pub router: OffloadRouter,
    pub s3_state: S3GatewayState,
    pub dns_zone: SplitDnsZone,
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
    pub fn cluster_members(&self) -> (Option<u64>, Vec<nexus_raft::ClusterMember>) {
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
                members.push(nexus_raft::ClusterMember {
                    node_id: id,
                    addr: format!("10.20.{rack}.{host}:50051"),
                    is_voter: id <= 5,
                    is_leader: false,
                });
            }
        }
        (leader, members)
    }

    /// Hot-reloads router tables, S3 buckets/SigV4 upstreams, and split-DNS from committed Raft state.
    pub fn sync_live_engines(&self, state: &ClusterState) -> Result<(), String> {
        self.router
            .reload(state.providers.clone(), state.offloads.clone())
            .map_err(|e| e.to_string())?;

        let mut buckets = BTreeMap::new();
        for (route_id, route) in &state.offloads {
            if let OffloadRoute::S3(s3) = route {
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

        // Register workload DNS entries on the split-DNS zone using IPAM-allocated SDN IPs.
        for (id, wk) in &state.workloads {
            if let Ok(plan) = self.workloads.plan(id, wk)
                && !plan.dns_name.is_empty()
            {
                self.dns_zone.register(&plan.dns_name, plan.ip);
            }
        }
        Ok(())
    }
}

fn is_valid_secret_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

#[tonic::async_trait]
impl NexusControl for ControlService {
    async fn get_status(
        &self,
        _request: Request<StatusRequest>,
    ) -> Result<Response<StatusResponse>, Status> {
        let rs = self.raft.status();
        let st = self.raft.state();
        Ok(Response::new(StatusResponse {
            node_id: rs.node_id,
            raft_role: rs.role,
            raft_term: rs.current_term,
            last_applied_index: rs.last_applied_index,
            vault_unsealed: true,
            providers_count: st.providers.len() as u32,
            offloads_count: st.offloads.len() as u32,
            workloads_count: st.workloads.len() as u32,
            secrets_count: st.secrets.len() as u32,
        }))
    }

    async fn apply_manifests(
        &self,
        request: Request<ApplyRequest>,
    ) -> Result<Response<ApplyResponse>, Status> {
        let req = request.into_inner();
        let files: Vec<(PathBuf, String)> = req
            .files
            .into_iter()
            .map(|f| (PathBuf::from(f.path), f.toml_content))
            .collect();

        let bundle = ConfigBundle::load_in_memory(&files)
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        let report = bundle.validate();

        let diagnostics: Vec<DiagnosticMessage> = report
            .diagnostics
            .iter()
            .map(|d| DiagnosticMessage {
                severity: match d.severity {
                    Severity::Error => "error".into(),
                    Severity::Warning => "warning".into(),
                },
                file: d
                    .file
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                subject: d.subject.clone(),
                message: d.message.clone(),
            })
            .collect();

        if !report.is_ok() || req.dry_run {
            return Ok(Response::new(ApplyResponse {
                applied: false,
                raft_index: 0,
                providers_count: report.providers_count as u32,
                offloads_count: report.offloads_count as u32,
                workloads_count: report.workloads_count as u32,
                diagnostics,
            }));
        }

        let providers: BTreeMap<_, _> = bundle
            .providers
            .into_iter()
            .map(|(id, (_, v))| (id.as_str().to_string(), v))
            .collect();
        let offloads: BTreeMap<_, _> = bundle
            .offloads
            .into_iter()
            .map(|(id, (_, v))| (id.as_str().to_string(), v))
            .collect();
        let workloads: BTreeMap<_, _> = bundle
            .workloads
            .into_iter()
            .map(|(id, (_, v))| (id.as_str().to_string(), v))
            .collect();

        let (raft_index, _) = self
            .raft
            .commit(StateCommand::ApplyBundle {
                providers,
                offloads,
                workloads,
            })
            .await
            .map_err(|e| Status::internal(e.to_string()))?;

        self.sync_live_engines(&self.raft.state())
            .map_err(Status::internal)?;

        Ok(Response::new(ApplyResponse {
            applied: true,
            raft_index,
            providers_count: report.providers_count as u32,
            offloads_count: report.offloads_count as u32,
            workloads_count: report.workloads_count as u32,
            diagnostics,
        }))
    }

    async fn list_resources(
        &self,
        _request: Request<ListResourcesRequest>,
    ) -> Result<Response<ListResourcesResponse>, Status> {
        let st = self.raft.state();
        Ok(Response::new(ListResourcesResponse {
            providers: st.providers.keys().cloned().collect(),
            offloads: st.offloads.keys().cloned().collect(),
            workloads: st.workloads.keys().cloned().collect(),
        }))
    }

    async fn put_secret(
        &self,
        request: Request<PutSecretRequest>,
    ) -> Result<Response<PutSecretResponse>, Status> {
        let req = request.into_inner();
        if !is_valid_secret_path(&req.path) {
            return Err(Status::invalid_argument(format!(
                "invalid secret path '{}'",
                req.path
            )));
        }
        let sealed = self
            .vault
            .seal(&req.path, &req.plaintext)
            .map_err(|e| Status::internal(e.to_string()))?;

        let (raft_index, _) = self
            .raft
            .commit(StateCommand::PutSecret {
                path: req.path.clone(),
                sealed,
            })
            .await
            .map_err(|e| Status::internal(e.to_string()))?;

        let _ = self.sync_live_engines(&self.raft.state());

        Ok(Response::new(PutSecretResponse {
            vault_uri: format!("vault://{}", req.path),
            raft_index,
        }))
    }

    async fn list_secrets(
        &self,
        _request: Request<ListSecretsRequest>,
    ) -> Result<Response<ListSecretsResponse>, Status> {
        let paths = self.raft.state().secrets.keys().cloned().collect();
        Ok(Response::new(ListSecretsResponse { paths }))
    }

    async fn delete_secret(
        &self,
        request: Request<DeleteSecretRequest>,
    ) -> Result<Response<DeleteSecretResponse>, Status> {
        let req = request.into_inner();
        if !is_valid_secret_path(&req.path) {
            return Err(Status::invalid_argument(format!(
                "invalid secret path '{}'",
                req.path
            )));
        }
        let (raft_index, resp) = self
            .raft
            .commit(StateCommand::DeleteSecret { path: req.path })
            .await
            .map_err(|e| Status::internal(e.to_string()))?;

        let deleted = matches!(resp, StateResponse::SecretDeleted { deleted: true });
        Ok(Response::new(DeleteSecretResponse {
            deleted,
            raft_index,
        }))
    }

    async fn join_cluster(
        &self,
        request: Request<JoinClusterRequest>,
    ) -> Result<Response<JoinClusterResponse>, Status> {
        let req = request.into_inner();
        self.raft
            .add_voter(req.node_id, req.addr)
            .await
            .map_err(|e| Status::failed_precondition(e.to_string()))?;
        let leader_id = self.raft.status().leader_id.unwrap_or(0);
        Ok(Response::new(JoinClusterResponse {
            joined: true,
            leader_id,
        }))
    }

    async fn list_cluster_nodes(
        &self,
        _request: Request<ListClusterNodesRequest>,
    ) -> Result<Response<ListClusterNodesResponse>, Status> {
        let (leader, members) = self.cluster_members();
        let nodes = members
            .into_iter()
            .map(|m| ClusterNodeInfo {
                node_id: m.node_id,
                addr: m.addr,
                is_voter: m.is_voter,
                is_leader: m.is_leader,
            })
            .collect();
        Ok(Response::new(ListClusterNodesResponse {
            leader_id: leader.unwrap_or(0),
            nodes,
        }))
    }

    async fn check_updates(
        &self,
        _request: Request<CheckUpdatesRequest>,
    ) -> Result<Response<CheckUpdatesResponse>, Status> {
        let res = self
            .updater
            .check_updates()
            .await
            .map_err(map_updater_err)?;
        Ok(Response::new(CheckUpdatesResponse {
            channel: res.channel.as_str().into(),
            repo_url: res.repo_url,
            snapshot_backend: res.snapshot_backend,
            reboot_required: res.reboot_required,
            pending: res
                .pending
                .into_iter()
                .map(|p| PendingPackageInfo {
                    name: p.name,
                    current_version: p.current_version,
                    candidate_version: p.candidate_version,
                    is_nexus_package: p.is_nexus_package,
                    requires_reboot: p.requires_reboot,
                })
                .collect(),
        }))
    }

    async fn apply_updates(
        &self,
        request: Request<ApplyUpdatesRequest>,
    ) -> Result<Response<ApplyUpdatesResponse>, Status> {
        let req = request.into_inner();
        let (leader_id, members) = self.raft.members();
        let total_voters = members.iter().filter(|m| m.is_voter).count().max(1);
        let is_leader = leader_id == Some(self.raft.status().node_id);

        let res = self
            .updater
            .apply_updates(
                ApplyOptions {
                    nexus_only: req.nexus_only,
                    dry_run: req.dry_run,
                    skip_snapshot: req.skip_snapshot,
                    force: req.force,
                },
                QuorumContext {
                    total_voters,
                    is_leader,
                },
            )
            .await
            .map_err(map_updater_err)?;

        Ok(Response::new(ApplyUpdatesResponse {
            applied: res.applied,
            dry_run: res.dry_run,
            snapshot_id: res.snapshot_id.unwrap_or_default(),
            upgraded_packages: res.upgraded_packages,
            reboot_required: res.reboot_required,
            message: res.message,
        }))
    }

    async fn list_snapshots(
        &self,
        _request: Request<ListSnapshotsRequest>,
    ) -> Result<Response<ListSnapshotsResponse>, Status> {
        let snaps = self
            .updater
            .list_snapshots()
            .await
            .map_err(map_updater_err)?;
        Ok(Response::new(ListSnapshotsResponse {
            snapshots: snaps
                .into_iter()
                .map(|s| SnapshotRecord {
                    id: s.id,
                    backend: s.backend,
                    created: s.created,
                })
                .collect(),
        }))
    }

    async fn rollback_update(
        &self,
        request: Request<RollbackUpdateRequest>,
    ) -> Result<Response<RollbackUpdateResponse>, Status> {
        let req = request.into_inner();
        let res = self
            .updater
            .rollback_snapshot(&req.snapshot_id)
            .await
            .map_err(map_updater_err)?;
        Ok(Response::new(RollbackUpdateResponse {
            snapshot_id: res.snapshot_id,
            reboot_required: res.reboot_required,
            message: res.message,
        }))
    }

    async fn set_update_channel(
        &self,
        request: Request<SetUpdateChannelRequest>,
    ) -> Result<Response<SetUpdateChannelResponse>, Status> {
        let req = request.into_inner();
        let channel: UpdateChannel = req.channel.parse().map_err(map_updater_err)?;
        let repo_url = (!req.repo_url.trim().is_empty()).then_some(req.repo_url);
        let cfg = self
            .updater
            .set_channel(channel, repo_url)
            .map_err(map_updater_err)?;
        Ok(Response::new(SetUpdateChannelResponse {
            channel: cfg.channel.as_str().into(),
            repo_url: cfg.repo_url,
        }))
    }

    async fn list_workloads(
        &self,
        request: Request<ListWorkloadsRequest>,
    ) -> Result<Response<ListWorkloadsResponse>, Status> {
        let filter = request.into_inner().kind_filter.trim().to_ascii_lowercase();
        let st = self.raft.state();
        let workloads = self
            .workloads
            .list(&st.workloads)
            .into_iter()
            .filter(|w| filter.is_empty() || w.kind.starts_with(&filter))
            .map(to_proto_workload)
            .collect();
        Ok(Response::new(ListWorkloadsResponse { workloads }))
    }

    async fn start_workload(
        &self,
        request: Request<StartWorkloadRequest>,
    ) -> Result<Response<WorkloadActionResponse>, Status> {
        let req = request.into_inner();
        let wk = self
            .raft
            .state()
            .workloads
            .get(&req.id)
            .cloned()
            .ok_or_else(|| Status::not_found(format!("workload '{}' not found", req.id)))?;
        let summary = self
            .workloads
            .start(&req.id, &wk, &self.dns_zone, req.dry_run)
            .await
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(WorkloadActionResponse {
            workload: Some(to_proto_workload(summary)),
        }))
    }

    async fn stop_workload(
        &self,
        request: Request<StopWorkloadRequest>,
    ) -> Result<Response<WorkloadActionResponse>, Status> {
        let req = request.into_inner();
        let wk = self
            .raft
            .state()
            .workloads
            .get(&req.id)
            .cloned()
            .ok_or_else(|| Status::not_found(format!("workload '{}' not found", req.id)))?;
        let summary = self
            .workloads
            .stop(&req.id, &wk, req.force)
            .await
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(WorkloadActionResponse {
            workload: Some(to_proto_workload(summary)),
        }))
    }

    async fn restart_workload(
        &self,
        request: Request<RestartWorkloadRequest>,
    ) -> Result<Response<WorkloadActionResponse>, Status> {
        let req = request.into_inner();
        let wk = self
            .raft
            .state()
            .workloads
            .get(&req.id)
            .cloned()
            .ok_or_else(|| Status::not_found(format!("workload '{}' not found", req.id)))?;
        let _ = self.workloads.stop(&req.id, &wk, false).await;
        let summary = self
            .workloads
            .start(&req.id, &wk, &self.dns_zone, false)
            .await
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(WorkloadActionResponse {
            workload: Some(to_proto_workload(summary)),
        }))
    }

    async fn inspect_workload(
        &self,
        request: Request<InspectWorkloadRequest>,
    ) -> Result<Response<InspectWorkloadResponse>, Status> {
        let req = request.into_inner();
        let wk = self
            .raft
            .state()
            .workloads
            .get(&req.id)
            .cloned()
            .ok_or_else(|| Status::not_found(format!("workload '{}' not found", req.id)))?;
        let summary = self
            .workloads
            .summary(&req.id, &wk)
            .map_err(Status::failed_precondition)?;
        let config_preview = summary.config_preview.clone();
        Ok(Response::new(InspectWorkloadResponse {
            workload: Some(to_proto_workload(summary)),
            config_preview,
        }))
    }

    async fn get_workload_logs(
        &self,
        request: Request<GetWorkloadLogsRequest>,
    ) -> Result<Response<GetWorkloadLogsResponse>, Status> {
        let req = request.into_inner();
        if !self.raft.state().workloads.contains_key(&req.id) {
            return Err(Status::not_found(format!("workload '{}' not found", req.id)));
        }
        let logs = self
            .workloads
            .tail_logs(&req.id, req.tail_lines as usize)
            .map_err(Status::internal)?;
        Ok(Response::new(GetWorkloadLogsResponse { id: req.id, logs }))
    }
}

fn to_proto_workload(s: WorkloadSummary) -> WorkloadInfo {
    WorkloadInfo {
        id: s.id,
        kind: s.kind,
        state: s.state.as_str().into(),
        pid: s.pid,
        ip: s.ip,
        dns_name: s.dns_name,
        vcpus: s.vcpus,
        memory_bytes: s.memory_bytes,
        command_line: s.command_line,
        log_path: s.log_path,
        message: s.message,
    }
}

fn map_updater_err(err: UpdaterError) -> Status {
    match err {
        UpdaterError::InvalidChannel(_)
        | UpdaterError::InvalidRepoUrl(_)
        | UpdaterError::InvalidSnapshotName(_) => Status::invalid_argument(err.to_string()),
        UpdaterError::QuorumBlocked(_)
        | UpdaterError::AptUnavailable(_)
        | UpdaterError::SnapshotUnavailable => Status::failed_precondition(err.to_string()),
        UpdaterError::CommandFailed { .. } | UpdaterError::Io(_) => {
            Status::internal(err.to_string())
        }
    }
}
