use crate::TypeConfig;
use nexus_proto::raft::RaftPayload;
use nexus_proto::raft::raft_internal_client::RaftInternalClient;
use nexus_proto::raft::raft_internal_server::RaftInternal;
use openraft::error::{InstallSnapshotError, NetworkError, RPCError, RaftError, Unreachable};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use openraft::{BasicNode, Raft};
use tonic::transport::{Channel, ClientTlsConfig};
use tonic::{Request, Response, Status};

/// Node-to-node gRPC `RaftNetworkFactory` supporting mTLS (or plaintext in dev/test mode).
#[derive(Clone, Default)]
pub struct GrpcRaftNetworkFactory {
    tls: Option<ClientTlsConfig>,
}

impl GrpcRaftNetworkFactory {
    pub fn new(tls: Option<ClientTlsConfig>) -> Self {
        Self { tls }
    }
}

pub struct GrpcRaftClient {
    endpoint: String,
    tls: Option<ClientTlsConfig>,
    cached: Option<RaftInternalClient<Channel>>,
}

impl GrpcRaftClient {
    async fn client(&mut self) -> Result<&mut RaftInternalClient<Channel>, std::io::Error> {
        if self.cached.is_none() {
            let mut ep = Channel::from_shared(self.endpoint.clone())
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            if let Some(tls) = &self.tls {
                ep = ep
                    .tls_config(tls.clone())
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
            }
            let ch = ep
                .connect()
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            self.cached = Some(RaftInternalClient::new(ch));
        }
        Ok(self.cached.as_mut().expect("cached client"))
    }
}

impl RaftNetworkFactory<TypeConfig> for GrpcRaftNetworkFactory {
    type Network = GrpcRaftClient;

    async fn new_client(&mut self, _target: u64, node: &BasicNode) -> Self::Network {
        let endpoint = if node.addr.starts_with("http://") || node.addr.starts_with("https://") {
            node.addr.clone()
        } else if self.tls.is_some() {
            format!("https://{}", node.addr)
        } else {
            format!("http://{}", node.addr)
        };
        GrpcRaftClient {
            endpoint,
            tls: self.tls.clone(),
            cached: None,
        }
    }
}

impl RaftNetwork<TypeConfig> for GrpcRaftClient {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<AppendEntriesResponse<u64>, RPCError<u64, BasicNode, RaftError<u64>>> {
        let json = serde_json::to_vec(&rpc)
            .map_err(|e| RPCError::Network(NetworkError::new(&e)))?;
        let client = self
            .client()
            .await
            .map_err(|e| RPCError::Unreachable(Unreachable::new(&e)))?;
        let resp = client
            .append_entries(RaftPayload { json })
            .await
            .map_err(|e| {
                self.cached = None;
                RPCError::Network(NetworkError::new(&std::io::Error::other(e.to_string())))
            })?
            .into_inner();
        serde_json::from_slice(&resp.json).map_err(|e| RPCError::Network(NetworkError::new(&e)))
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<
        InstallSnapshotResponse<u64>,
        RPCError<u64, BasicNode, RaftError<u64, InstallSnapshotError>>,
    > {
        let json = serde_json::to_vec(&rpc)
            .map_err(|e| RPCError::Network(NetworkError::new(&e)))?;
        let client = self
            .client()
            .await
            .map_err(|e| RPCError::Unreachable(Unreachable::new(&e)))?;
        let resp = client
            .install_snapshot(RaftPayload { json })
            .await
            .map_err(|e| {
                self.cached = None;
                RPCError::Network(NetworkError::new(&std::io::Error::other(e.to_string())))
            })?
            .into_inner();
        serde_json::from_slice(&resp.json).map_err(|e| RPCError::Network(NetworkError::new(&e)))
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<u64>,
        _option: RPCOption,
    ) -> Result<VoteResponse<u64>, RPCError<u64, BasicNode, RaftError<u64>>> {
        let json = serde_json::to_vec(&rpc)
            .map_err(|e| RPCError::Network(NetworkError::new(&e)))?;
        let client = self
            .client()
            .await
            .map_err(|e| RPCError::Unreachable(Unreachable::new(&e)))?;
        let resp = client
            .vote(RaftPayload { json })
            .await
            .map_err(|e| {
                self.cached = None;
                RPCError::Network(NetworkError::new(&std::io::Error::other(e.to_string())))
            })?
            .into_inner();
        serde_json::from_slice(&resp.json).map_err(|e| RPCError::Network(NetworkError::new(&e)))
    }
}

/// Tonic gRPC service handling incoming node-to-node Raft RPCs.
#[derive(Clone)]
pub struct RaftRpcService {
    raft: Raft<TypeConfig>,
}

impl RaftRpcService {
    pub fn new(raft: Raft<TypeConfig>) -> Self {
        Self { raft }
    }
}

#[tonic::async_trait]
impl RaftInternal for RaftRpcService {
    async fn append_entries(
        &self,
        request: Request<RaftPayload>,
    ) -> Result<Response<RaftPayload>, Status> {
        let rpc: AppendEntriesRequest<TypeConfig> = serde_json::from_slice(&request.into_inner().json)
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        let resp = self
            .raft
            .append_entries(rpc)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        let json = serde_json::to_vec(&resp).map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(RaftPayload { json }))
    }

    async fn vote(&self, request: Request<RaftPayload>) -> Result<Response<RaftPayload>, Status> {
        let rpc: VoteRequest<u64> = serde_json::from_slice(&request.into_inner().json)
            .map_err(|e| Status::invalid_argument(e.to_string()))?;
        let resp = self
            .raft
            .vote(rpc)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        let json = serde_json::to_vec(&resp).map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(RaftPayload { json }))
    }

    async fn install_snapshot(
        &self,
        request: Request<RaftPayload>,
    ) -> Result<Response<RaftPayload>, Status> {
        let rpc: InstallSnapshotRequest<TypeConfig> =
            serde_json::from_slice(&request.into_inner().json)
                .map_err(|e| Status::invalid_argument(e.to_string()))?;
        let resp = self
            .raft
            .install_snapshot(rpc)
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        let json = serde_json::to_vec(&resp).map_err(|e| Status::internal(e.to_string()))?;
        Ok(Response::new(RaftPayload { json }))
    }
}
