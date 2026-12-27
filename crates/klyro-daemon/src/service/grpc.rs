use super::{ControlService, ManifestApplyErr, WorkloadOpErr, is_valid_secret_path};
use crate::workloads::WorkloadSummary;
use klyro_core::validate::Severity;
use klyro_proto::api::klyro_control_server::KlyroControl;
use klyro_proto::api::{
    ApplyRequest, ApplyResponse, ApplyUpdatesRequest, ApplyUpdatesResponse, CheckUpdatesRequest,
    CheckUpdatesResponse, ClusterNodeInfo, DeleteSecretRequest, DeleteSecretResponse,
    DiagnosticMessage, GetWorkloadLogsRequest, GetWorkloadLogsResponse, InspectWorkloadRequest,
    InspectWorkloadResponse, JoinClusterRequest, JoinClusterResponse, ListClusterNodesRequest,
    ListClusterNodesResponse, ListResourcesRequest, ListResourcesResponse, ListSecretsRequest,
    ListSecretsResponse, ListSnapshotsRequest, ListSnapshotsResponse, ListWorkloadsRequest,
    ListWorkloadsResponse, PendingPackageInfo, PutSecretRequest, PutSecretResponse,
    RestartWorkloadRequest, RollbackUpdateRequest, RollbackUpdateResponse,
    SetUpdateChannelRequest, SetUpdateChannelResponse, SnapshotRecord, StartWorkloadRequest,
    SealVaultRequest, StatusRequest, StatusResponse, StopWorkloadRequest, UnsealVaultRequest,
    VaultStatusRequest, VaultStatusResponse, WorkloadActionResponse, WorkloadInfo,
};
use klyro_raft::{StateCommand, StateResponse};
use klyro_updater::{ApplyOptions, UpdateChannel, UpdaterError};
use klyro_vault::{KeyBackend, KeystoreStatus, VaultError};
use std::path::PathBuf;
use tonic::{Request, Response, Status};

#[tonic::async_trait]
impl KlyroControl for ControlService {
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
            vault_unsealed: !self.vault.is_sealed(),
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

        let outcome = self
            .apply_manifest_bundle(files, req.dry_run)
            .await
            .map_err(|e| match e {
                ManifestApplyErr::Invalid(m) => Status::invalid_argument(m),
                ManifestApplyErr::Internal(m) => Status::internal(m),
            })?;

        let diagnostics: Vec<DiagnosticMessage> = outcome
            .report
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

        Ok(Response::new(ApplyResponse {
            applied: outcome.applied,
            raft_index: outcome.raft_index,
            providers_count: outcome.report.providers_count as u32,
            offloads_count: outcome.report.offloads_count as u32,
            workloads_count: outcome.report.workloads_count as u32,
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
            .map_err(map_vault_err)?;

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
                    is_klyro_package: p.is_klyro_package,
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
        let quorum = self.quorum_context();

        let res = self
            .updater
            .apply_updates(
                ApplyOptions {
                    klyro_only: req.klyro_only,
                    dry_run: req.dry_run,
                    skip_snapshot: req.skip_snapshot,
                    force: req.force,
                },
                quorum,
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
        let summary = self
            .start_workload_op(&req.id, req.dry_run)
            .await
            .map_err(map_workload_err)?;
        Ok(Response::new(WorkloadActionResponse {
            workload: Some(to_proto_workload(summary)),
        }))
    }

    async fn stop_workload(
        &self,
        request: Request<StopWorkloadRequest>,
    ) -> Result<Response<WorkloadActionResponse>, Status> {
        let req = request.into_inner();
        let summary = self
            .stop_workload_op(&req.id, req.force)
            .await
            .map_err(map_workload_err)?;
        Ok(Response::new(WorkloadActionResponse {
            workload: Some(to_proto_workload(summary)),
        }))
    }

    async fn restart_workload(
        &self,
        request: Request<RestartWorkloadRequest>,
    ) -> Result<Response<WorkloadActionResponse>, Status> {
        let req = request.into_inner();
        let summary = self
            .restart_workload_op(&req.id)
            .await
            .map_err(map_workload_err)?;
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

    async fn get_vault_status(
        &self,
        _request: Request<VaultStatusRequest>,
    ) -> Result<Response<VaultStatusResponse>, Status> {
        let ks = self.keystore.clone();
        let v = self.vault.clone();
        let st = tokio::task::spawn_blocking(move || ks.status(&v))
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(to_proto_vault_status(st)))
    }

    async fn unseal_vault(
        &self,
        request: Request<UnsealVaultRequest>,
    ) -> Result<Response<VaultStatusResponse>, Status> {
        let pw = request.into_inner().passphrase;
        let ks = self.keystore.clone();
        let v = self.vault.clone();
        let st = tokio::task::spawn_blocking(move || ks.unseal_from_sealed_file(&v, &pw))
            .await
            .map_err(|e| Status::internal(e.to_string()))?
            .map_err(map_vault_err)?;
        self.reconcile_after_unseal().await;
        Ok(Response::new(to_proto_vault_status(st)))
    }

    async fn seal_vault(
        &self,
        _request: Request<SealVaultRequest>,
    ) -> Result<Response<VaultStatusResponse>, Status> {
        let st = self.keystore.seal_live(&self.vault).map_err(map_vault_err)?;
        let _ = self.sync_offload_engines(&self.raft.state());
        self.tasks.notify_state_changed("host");
        self.tasks.notify_state_changed("offloads");
        Ok(Response::new(to_proto_vault_status(st)))
    }
}

fn to_proto_vault_status(st: KeystoreStatus) -> VaultStatusResponse {
    let backend = match st.backend {
        KeyBackend::PlaintextFile => "plaintext_file",
        KeyBackend::SystemdCreds => "systemd_creds",
        KeyBackend::SealedBoot => "sealed_boot",
    };
    VaultStatusResponse {
        sealed: st.sealed,
        sealed_boot: st.sealed_boot,
        backend: backend.into(),
        key_id: st.key_id.unwrap_or_default(),
        active_path: st.active_path,
        systemd_creds_available: st.systemd_creds.available,
        tpm2_available: st.systemd_creds.tpm2_available,
        tpm2_status: st.systemd_creds.tpm2_status,
        credential_injected: st.systemd_creds.credential_injected,
        dropin_installed: st.systemd_creds.dropin_installed,
    }
}

fn map_vault_err(err: VaultError) -> Status {
    match err {
        VaultError::AuthFailed => Status::unauthenticated(err.to_string()),
        VaultError::Sealed => Status::failed_precondition(err.to_string()),
        VaultError::Crypto(_) => Status::invalid_argument(err.to_string()),
        VaultError::Io(_) | VaultError::Pki(_) => Status::internal(err.to_string()),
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

fn map_workload_err(err: WorkloadOpErr) -> Status {
    match err {
        WorkloadOpErr::NotFound(m) => Status::not_found(m),
        WorkloadOpErr::Failed(m) => Status::failed_precondition(m),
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
