pub mod state;
pub mod storage;

pub use state::{ClusterState, StateCommand, StateResponse};

use openraft::error::{InstallSnapshotError, RPCError, RaftError, Unreachable};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use openraft::{BasicNode, Config, Raft};
use redb::Database;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use storage::{RedbLogStore, RedbStateMachine};
use thiserror::Error;

openraft::declare_raft_types!(
    pub TypeConfig:
        D = StateCommand,
        R = StateResponse,
        NodeId = u64,
        Node = BasicNode,
        Entry = openraft::Entry<TypeConfig>,
        SnapshotData = Cursor<Vec<u8>>,
);

#[derive(Debug, Error)]
pub enum RaftStoreError {
    #[error("redb error: {0}")]
    Redb(#[from] Box<redb::Error>),

    #[error("raft error: {0}")]
    Raft(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Phase 0B single-node network stub; Phase 4 replaces this with mTLS gRPC node-to-node transport.
#[derive(Clone, Default)]
struct SingleNodeNetwork;

impl RaftNetworkFactory<TypeConfig> for SingleNodeNetwork {
    type Network = Self;

    async fn new_client(&mut self, _target: u64, _node: &BasicNode) -> Self::Network {
        Self
    }
}

impl RaftNetwork<TypeConfig> for SingleNodeNetwork {
    async fn append_entries(
        &mut self,
        _rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<AppendEntriesResponse<u64>, RPCError<u64, BasicNode, RaftError<u64>>> {
        Err(RPCError::Unreachable(Unreachable::new(&std::io::Error::other(
            "multi-node Raft transport not enabled yet",
        ))))
    }

    async fn install_snapshot(
        &mut self,
        _rpc: InstallSnapshotRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<
        InstallSnapshotResponse<u64>,
        RPCError<u64, BasicNode, RaftError<u64, InstallSnapshotError>>,
    > {
        Err(RPCError::Unreachable(Unreachable::new(&std::io::Error::other(
            "multi-node Raft transport not enabled yet",
        ))))
    }

    async fn vote(
        &mut self,
        _rpc: VoteRequest<u64>,
        _option: RPCOption,
    ) -> Result<VoteResponse<u64>, RPCError<u64, BasicNode, RaftError<u64>>> {
        Err(RPCError::Unreachable(Unreachable::new(&std::io::Error::other(
            "multi-node Raft transport not enabled yet",
        ))))
    }
}

#[derive(Debug, Clone)]
pub struct RaftStatus {
    pub node_id: u64,
    pub role: String,
    pub current_term: u64,
    pub last_applied_index: u64,
}

/// Embedded single-node-to-HA Raft control-plane handle backed by `redb`.
#[derive(Clone)]
pub struct NexusRaft {
    node_id: u64,
    raft: Raft<TypeConfig>,
    state_machine: RedbStateMachine,
}

impl NexusRaft {
    pub async fn open(node_id: u64, addr: String, db_path: &Path) -> Result<Self, RaftStoreError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Arc::new(
            Database::create(db_path).map_err(|e| RaftStoreError::Redb(Box::new(e.into())))?,
        );
        let log_store = RedbLogStore::new(db.clone()).map_err(|e| RaftStoreError::Redb(Box::new(e)))?;
        let state_machine =
            RedbStateMachine::new(db).map_err(|e| RaftStoreError::Raft(e.to_string()))?;

        let config = Arc::new(
            Config {
                cluster_name: "nexus".to_string(),
                heartbeat_interval: 250,
                election_timeout_min: 500,
                election_timeout_max: 1000,
                ..Default::default()
            }
            .validate()
            .map_err(|e| RaftStoreError::Raft(e.to_string()))?,
        );

        let raft = Raft::new(
            node_id,
            config,
            SingleNodeNetwork,
            log_store,
            state_machine.clone(),
        )
        .await
        .map_err(|e| RaftStoreError::Raft(e.to_string()))?;

        // Bootstrap single-node membership on fresh store; ignore AlreadyInitialized on restart.
        let mut nodes = BTreeMap::new();
        nodes.insert(node_id, BasicNode { addr });
        let _ = raft.initialize(nodes).await;

        // Wait briefly for single-node leader election so immediate writes succeed.
        let mut metrics_rx = raft.metrics();
        for _ in 0..40 {
            if metrics_rx.borrow().current_leader == Some(node_id) {
                break;
            }
            if tokio::time::timeout(
                std::time::Duration::from_millis(50),
                metrics_rx.changed(),
            )
            .await
            .is_err()
            {
                break;
            }
        }

        Ok(Self {
            node_id,
            raft,
            state_machine,
        })
    }

    pub async fn commit(&self, cmd: StateCommand) -> Result<(u64, StateResponse), RaftStoreError> {
        let resp = self
            .raft
            .client_write(cmd)
            .await
            .map_err(|e| RaftStoreError::Raft(e.to_string()))?;
        Ok((resp.log_id.index, resp.data))
    }

    pub fn state(&self) -> ClusterState {
        self.state_machine.snapshot_state()
    }

    pub fn status(&self) -> RaftStatus {
        let m = self.raft.metrics().borrow().clone();
        RaftStatus {
            node_id: self.node_id,
            role: format!("{:?}", m.state),
            current_term: m.current_term,
            last_applied_index: m.last_applied.map(|l| l.index).unwrap_or(0),
        }
    }

    pub async fn shutdown(&self) {
        let _ = self.raft.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_vault::{MasterKey, Vault};

    #[tokio::test]
    async fn single_node_raft_persists_across_restart() {
        let dir = std::env::temp_dir().join("nexus_raft_restart_test");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("state.redb");

        let vault = Vault::new(MasterKey::generate());
        let sealed = vault.seal("providers/r2", b"secret-key").unwrap();

        {
            let raft = NexusRaft::open(1, "127.0.0.1:50051".into(), &db_path)
                .await
                .unwrap();
            let (idx, _) = raft
                .commit(StateCommand::PutSecret {
                    path: "providers/r2".into(),
                    sealed: sealed.clone(),
                })
                .await
                .unwrap();
            assert!(idx >= 1);
            assert_eq!(raft.state().secrets.len(), 1);
            raft.shutdown().await;
        }

        {
            let raft = NexusRaft::open(1, "127.0.0.1:50051".into(), &db_path)
                .await
                .unwrap();
            let restored = raft.state().secrets.get("providers/r2").cloned().unwrap();
            assert_eq!(vault.unseal("providers/r2", &restored).unwrap(), b"secret-key");
            raft.shutdown().await;
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
