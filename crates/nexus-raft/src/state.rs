use nexus_core::manifest::{OffloadRoute, Provider, Workload};
use nexus_vault::SealedSecret;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Replicated control-plane state committed through Raft.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClusterState {
    pub providers: BTreeMap<String, Provider>,
    pub offloads: BTreeMap<String, OffloadRoute>,
    pub workloads: BTreeMap<String, Workload>,
    pub secrets: BTreeMap<String, SealedSecret>,
    pub spend_ledger_usd: BTreeMap<String, f64>,
}

/// Deterministic commands replicated across the Raft log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StateCommand {
    ApplyBundle {
        providers: BTreeMap<String, Provider>,
        offloads: BTreeMap<String, OffloadRoute>,
        workloads: BTreeMap<String, Workload>,
    },
    PutSecret {
        path: String,
        sealed: SealedSecret,
    },
    DeleteSecret {
        path: String,
    },
    RecordSpend {
        route_id: String,
        usd_delta: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StateResponse {
    Applied {
        providers: usize,
        offloads: usize,
        workloads: usize,
    },
    SecretStored {
        path: String,
    },
    SecretDeleted {
        deleted: bool,
    },
    SpendRecorded {
        total_usd: f64,
    },
}

impl ClusterState {
    pub fn apply(&mut self, cmd: StateCommand) -> StateResponse {
        match cmd {
            StateCommand::ApplyBundle {
                providers,
                offloads,
                workloads,
            } => {
                self.providers = providers;
                self.offloads = offloads;
                self.workloads = workloads;
                StateResponse::Applied {
                    providers: self.providers.len(),
                    offloads: self.offloads.len(),
                    workloads: self.workloads.len(),
                }
            }
            StateCommand::PutSecret { path, sealed } => {
                self.secrets.insert(path.clone(), sealed);
                StateResponse::SecretStored { path }
            }
            StateCommand::DeleteSecret { path } => {
                let deleted = self.secrets.remove(&path).is_some();
                StateResponse::SecretDeleted { deleted }
            }
            StateCommand::RecordSpend {
                route_id,
                usd_delta,
            } => {
                let total = self.spend_ledger_usd.entry(route_id).or_insert(0.0);
                *total += usd_delta;
                StateResponse::SpendRecorded { total_usd: *total }
            }
        }
    }
}
