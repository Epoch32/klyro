pub mod network;
pub mod state;
pub mod storage;

pub use network::{GrpcRaftNetworkFactory, RaftRpcService};
pub use state::{ClusterState, StateCommand, StateResponse};

use klyro_proto::raft::raft_internal_server::RaftInternalServer;
use openraft::{BasicNode, Config, Raft};
use redb::Database;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use storage::{RedbLogStore, RedbStateMachine};
use thiserror::Error;
use tonic::transport::ClientTlsConfig;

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

#[derive(Debug, Clone)]
pub struct RaftStatus {
    pub node_id: u64,
    pub leader_id: Option<u64>,
    pub role: String,
    pub current_term: u64,
    pub last_applied_index: u64,
}

#[derive(Debug, Clone)]
pub struct ClusterMember {
    pub node_id: u64,
    pub addr: String,
    pub is_voter: bool,
    pub is_leader: bool,
}

/// Embedded single-node-to-HA Raft control-plane handle backed by `redb` + mTLS gRPC transport.
#[derive(Clone)]
pub struct KlyroRaft {
    node_id: u64,
    raft: Raft<TypeConfig>,
    state_machine: RedbStateMachine,
}

impl KlyroRaft {
    pub async fn open(node_id: u64, addr: String, db_path: &Path) -> Result<Self, RaftStoreError> {
        Self::open_with_options(node_id, addr, db_path, true, None).await
    }

    pub async fn open_with_options(
        node_id: u64,
        addr: String,
        db_path: &Path,
        bootstrap_self: bool,
        client_tls: Option<ClientTlsConfig>,
    ) -> Result<Self, RaftStoreError> {
        let db_path = db_path.to_path_buf();
        let (log_store, state_machine) = tokio::task::spawn_blocking(move || {
            if let Some(parent) = db_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let db = Arc::new(
                Database::create(&db_path).map_err(|e| RaftStoreError::Redb(Box::new(e.into())))?,
            );
            let log_store =
                RedbLogStore::new(db.clone()).map_err(|e| RaftStoreError::Redb(Box::new(e)))?;
            let state_machine =
                RedbStateMachine::new(db).map_err(|e| RaftStoreError::Raft(e.to_string()))?;
            Ok::<_, RaftStoreError>((log_store, state_machine))
        })
        .await
        .map_err(|e| RaftStoreError::Raft(e.to_string()))??;

        let config = Arc::new(
            Config {
                cluster_name: "klyro".to_string(),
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
            GrpcRaftNetworkFactory::new(client_tls),
            log_store,
            state_machine.clone(),
        )
        .await
        .map_err(|e| RaftStoreError::Raft(e.to_string()))?;

        if bootstrap_self {
            let mut nodes = BTreeMap::new();
            nodes.insert(node_id, BasicNode { addr });
            let _ = raft.initialize(nodes).await;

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
        }

        Ok(Self {
            node_id,
            raft,
            state_machine,
        })
    }

    pub fn rpc_server(&self) -> RaftInternalServer<RaftRpcService> {
        RaftInternalServer::new(RaftRpcService::new(self.raft.clone()))
    }

    /// Adds a peer node as a learner, replicates logs, and promotes it to a full Raft voter.
    pub async fn add_voter(&self, node_id: u64, addr: String) -> Result<(), RaftStoreError> {
        self.raft
            .add_learner(node_id, BasicNode { addr }, true)
            .await
            .map_err(|e| RaftStoreError::Raft(e.to_string()))?;

        let mut voters: BTreeSet<u64> = self
            .raft
            .metrics()
            .borrow()
            .membership_config
            .membership()
            .voter_ids()
            .collect();
        voters.insert(node_id);

        self.raft
            .change_membership(voters, false)
            .await
            .map_err(|e| RaftStoreError::Raft(e.to_string()))?;
        Ok(())
    }

    pub fn members(&self) -> (Option<u64>, Vec<ClusterMember>) {
        let metrics_rx = self.raft.metrics();
        let m = metrics_rx.borrow();
        let leader = m.current_leader;
        let membership = m.membership_config.membership();
        let voters: BTreeSet<u64> = membership.voter_ids().collect();
        let nodes = membership
            .nodes()
            .map(|(id, node)| ClusterMember {
                node_id: *id,
                addr: node.addr.clone(),
                is_voter: voters.contains(id),
                is_leader: leader == Some(*id),
            })
            .collect();
        (leader, nodes)
    }

    pub async fn commit(&self, cmd: StateCommand) -> Result<(u64, StateResponse), RaftStoreError> {
        let resp = self
            .raft
            .client_write(cmd)
            .await
            .map_err(|e| RaftStoreError::Raft(e.to_string()))?;
        Ok((resp.log_id.index, resp.data))
    }

    pub fn state(&self) -> Arc<ClusterState> {
        self.state_machine.snapshot_state()
    }

    pub fn status(&self) -> RaftStatus {
        let metrics_rx = self.raft.metrics();
        let m = metrics_rx.borrow();
        RaftStatus {
            node_id: self.node_id,
            leader_id: m.current_leader,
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
    use klyro_vault::{MasterKey, Vault};

    #[tokio::test]
    async fn single_node_raft_persists_across_restart() {
        let dir = std::env::temp_dir().join("klyro_raft_restart_test");
        let _ = std::fs::remove_dir_all(&dir);
        let db_path = dir.join("state.redb");

        let vault = Vault::new(MasterKey::generate());
        let sealed = vault.seal("providers/r2", b"secret-key").unwrap();

        {
            let raft = KlyroRaft::open(1, "127.0.0.1:50051".into(), &db_path)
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
            let raft = KlyroRaft::open(1, "127.0.0.1:50051".into(), &db_path)
                .await
                .unwrap();
            let restored = raft.state().secrets.get("providers/r2").cloned().unwrap();
            assert_eq!(vault.unseal("providers/r2", &restored).unwrap(), b"secret-key");
            raft.shutdown().await;
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
