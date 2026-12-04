use nexus_core::manifest::{OffloadRoute, Provider, WriteMode};
use nexus_core::validate::{ConfigBundle, Severity};
use nexus_engine_s3::{BucketConfig, HttpS3Backend, ObjectBackend, S3Credentials, S3GatewayState};
use nexus_offload_router::OffloadRouter;
use nexus_proto::api::nexus_control_server::NexusControl;
use nexus_proto::api::{
    ApplyRequest, ApplyResponse, ClusterNodeInfo, DeleteSecretRequest, DeleteSecretResponse,
    DiagnosticMessage, JoinClusterRequest, JoinClusterResponse, ListClusterNodesRequest,
    ListClusterNodesResponse, ListResourcesRequest, ListResourcesResponse, ListSecretsRequest,
    ListSecretsResponse, PutSecretRequest, PutSecretResponse, StatusRequest, StatusResponse,
};
use nexus_raft::{ClusterState, NexusRaft, StateCommand, StateResponse};
use nexus_sdn::SplitDnsZone;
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
}

impl ControlService {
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

        // Register workload DNS entries on the split-DNS zone (placeholder loopback until SDN IPAM binds).
        for wk in state.workloads.values() {
            if let Some(dns) = wk.dns_name() {
                self.dns_zone
                    .register(dns.as_str(), std::net::Ipv4Addr::LOCALHOST);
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
        let (leader, members) = self.raft.members();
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
}
