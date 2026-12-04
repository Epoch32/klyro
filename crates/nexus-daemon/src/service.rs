use nexus_core::validate::{ConfigBundle, Severity};
use nexus_offload_router::OffloadRouter;
use nexus_proto::api::nexus_control_server::NexusControl;
use nexus_proto::api::{
    ApplyRequest, ApplyResponse, DeleteSecretRequest, DeleteSecretResponse, DiagnosticMessage,
    ListResourcesRequest, ListResourcesResponse, ListSecretsRequest, ListSecretsResponse,
    PutSecretRequest, PutSecretResponse, StatusRequest, StatusResponse,
};
use nexus_raft::{NexusRaft, StateCommand, StateResponse};
use nexus_vault::Vault;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tonic::{Request, Response, Status};

#[derive(Clone)]
pub struct ControlService {
    pub raft: NexusRaft,
    pub vault: Arc<Vault>,
    pub router: OffloadRouter,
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
                providers: providers.clone(),
                offloads: offloads.clone(),
                workloads,
            })
            .await
            .map_err(|e| Status::internal(e.to_string()))?;

        self.router
            .reload(providers, offloads)
            .map_err(|e| Status::internal(e.to_string()))?;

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
}
