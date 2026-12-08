#![allow(clippy::result_large_err)]

use crate::state::{ClusterState, StateResponse};
use crate::TypeConfig;
use openraft::storage::{LogFlushed, LogState, RaftLogReader, RaftLogStorage, RaftSnapshotBuilder, RaftStateMachine};
use openraft::{
    Entry, EntryPayload, LogId, OptionalSend, Snapshot, SnapshotMeta, StorageError, StorageIOError,
    StoredMembership, Vote,
};
use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::fmt::Debug;
use std::io::Cursor;
use std::ops::RangeBounds;
use std::sync::{Arc, RwLock};

const LOG_TABLE: TableDefinition<u64, &[u8]> = TableDefinition::new("raft_log");
const META_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("raft_meta");

const KEY_VOTE: &str = "vote";
const KEY_LAST_PURGED: &str = "last_purged";
const KEY_STATE_MACHINE: &str = "state_machine";
const KEY_SNAPSHOT: &str = "snapshot";
const KEY_SNAPSHOT_META: &str = "snapshot_meta";
const KEY_SNAPSHOT_DATA: &str = "snapshot_data";

fn io_err(subject: openraft::ErrorSubject<u64>, verb: openraft::ErrorVerb, err: impl std::fmt::Display) -> StorageError<u64> {
    StorageError::IO {
        source: StorageIOError::new(
            subject,
            verb,
            openraft::AnyError::error(err.to_string()),
        ),
    }
}

/// Persistent `redb`-backed Raft log store.
#[derive(Clone)]
pub struct RedbLogStore {
    db: Arc<Database>,
}

impl RedbLogStore {
    pub fn new(db: Arc<Database>) -> Result<Self, redb::Error> {
        let txn = db.begin_write()?;
        {
            txn.open_table(LOG_TABLE)?;
            txn.open_table(META_TABLE)?;
        }
        txn.commit()?;
        Ok(Self { db })
    }

    fn read_meta<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<Option<T>, StorageError<u64>> {
        let txn = self
            .db
            .begin_read()
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Read, e))?;
        let table = txn
            .open_table(META_TABLE)
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Read, e))?;
        let Some(guard) = table
            .get(key)
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Read, e))?
        else {
            return Ok(None);
        };
        serde_json::from_slice(guard.value())
            .map(Some)
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Read, e))
    }

    fn write_meta<T: Serialize>(&self, key: &str, val: &T) -> Result<(), StorageError<u64>> {
        let bytes = serde_json::to_vec(val)
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, e))?;
        let txn = self
            .db
            .begin_write()
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, e))?;
        {
            let mut table = txn
                .open_table(META_TABLE)
                .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, e))?;
            table
                .insert(key, bytes.as_slice())
                .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, e))?;
        }
        txn.commit()
            .map_err(|e| io_err(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, e))
    }
    fn delete_log_range<RB: RangeBounds<u64>>(&self, range: RB) -> Result<(), StorageError<u64>> {
        let txn = self
            .db
            .begin_write()
            .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, e))?;
        {
            let mut table = txn
                .open_table(LOG_TABLE)
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, e))?;
            let keys: Vec<u64> = table
                .range(range)
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?
                .map(|r| r.map(|(k, _)| k.value()))
                .collect::<Result<_, _>>()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
            for k in keys {
                table
                    .remove(k)
                    .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, e))?;
            }
        }
        txn.commit()
            .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, e))
    }
}

async fn blocking_io<T: Send + 'static>(
    subject: openraft::ErrorSubject<u64>,
    verb: openraft::ErrorVerb,
    f: impl FnOnce() -> Result<T, StorageError<u64>> + Send + 'static,
) -> Result<T, StorageError<u64>> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| io_err(subject, verb, e))?
}

impl RaftLogReader<TypeConfig> for RedbLogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<Entry<TypeConfig>>, StorageError<u64>> {
        let range = (range.start_bound().cloned(), range.end_bound().cloned());
        let db = self.db.clone();
        blocking_io(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, move || {
            let txn = db
                .begin_read()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
            let table = txn
                .open_table(LOG_TABLE)
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
            let mut entries = Vec::new();
            for item in table
                .range(range)
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?
            {
                let (_, val) = item
                    .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
                let entry: Entry<TypeConfig> = serde_json::from_slice(val.value())
                    .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
                entries.push(entry);
            }
            Ok(entries)
        })
        .await
    }
}

impl RaftLogStorage<TypeConfig> for RedbLogStore {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> Result<LogState<TypeConfig>, StorageError<u64>> {
        let store = self.clone();
        blocking_io(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, move || {
            let last_purged_log_id: Option<LogId<u64>> = store.read_meta(KEY_LAST_PURGED)?;
            let txn = store
                .db
                .begin_read()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
            let table = txn
                .open_table(LOG_TABLE)
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?;
            let last_log_id = match table
                .last()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e))?
            {
                Some((_, val)) => {
                    let entry: Entry<TypeConfig> = serde_json::from_slice(val.value()).map_err(|e| {
                        io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Read, e)
                    })?;
                    Some(entry.log_id)
                }
                None => last_purged_log_id,
            };
            Ok(LogState {
                last_purged_log_id,
                last_log_id,
            })
        })
        .await
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn save_vote(&mut self, vote: &Vote<u64>) -> Result<(), StorageError<u64>> {
        let store = self.clone();
        let vote = *vote;
        blocking_io(openraft::ErrorSubject::Store, openraft::ErrorVerb::Write, move || {
            store.write_meta(KEY_VOTE, &vote)
        })
        .await
    }

    async fn read_vote(&mut self) -> Result<Option<Vote<u64>>, StorageError<u64>> {
        let store = self.clone();
        blocking_io(openraft::ErrorSubject::Store, openraft::ErrorVerb::Read, move || {
            store.read_meta(KEY_VOTE)
        })
        .await
    }

    async fn append<I>(&mut self, entries: I, callback: LogFlushed<TypeConfig>) -> Result<(), StorageError<u64>>
    where
        I: IntoIterator<Item = Entry<TypeConfig>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let entries: Vec<Entry<TypeConfig>> = entries.into_iter().collect();
        let db = self.db.clone();
        blocking_io(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, move || {
            let txn = db
                .begin_write()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, e))?;
            {
                let mut table = txn
                    .open_table(LOG_TABLE)
                    .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, e))?;
                for entry in entries {
                    let bytes = serde_json::to_vec(&entry).map_err(|e| {
                        io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, e)
                    })?;
                    table
                        .insert(entry.log_id.index, bytes.as_slice())
                        .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, e))?;
                }
            }
            txn.commit()
                .map_err(|e| io_err(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Write, e))
        })
        .await?;
        callback.log_io_completed(Ok(()));
        Ok(())
    }

    async fn truncate(&mut self, log_id: LogId<u64>) -> Result<(), StorageError<u64>> {
        let store = self.clone();
        blocking_io(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, move || {
            store.delete_log_range(log_id.index..)
        })
        .await
    }

    async fn purge(&mut self, log_id: LogId<u64>) -> Result<(), StorageError<u64>> {
        let store = self.clone();
        blocking_io(openraft::ErrorSubject::Logs, openraft::ErrorVerb::Delete, move || {
            store.write_meta(KEY_LAST_PURGED, &log_id)?;
            store.delete_log_range(..=log_id.index)
        })
        .await
    }
}

mod arc_cluster_state {
    use super::ClusterState;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(val: &Arc<ClusterState>, s: S) -> Result<S::Ok, S::Error> {
        val.as_ref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<ClusterState>, D::Error> {
        ClusterState::deserialize(d).map(Arc::new)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedSm {
    last_applied: Option<LogId<u64>>,
    last_membership: StoredMembership<u64, openraft::BasicNode>,
    #[serde(with = "arc_cluster_state")]
    data: Arc<ClusterState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSnapshot {
    meta: SnapshotMeta<u64, openraft::BasicNode>,
    data: Vec<u8>,
}

/// Persistent `redb`-backed Raft state machine holding [`ClusterState`].
#[derive(Clone)]
pub struct RedbStateMachine {
    db: Arc<Database>,
    inner: Arc<RwLock<PersistedSm>>,
    snapshot_seq: Arc<RwLock<u64>>,
}

impl RedbStateMachine {
    pub fn new(db: Arc<Database>) -> Result<Self, StorageError<u64>> {
        let txn = db
            .begin_read()
            .map_err(|e| io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Read, e))?;
        let table = txn
            .open_table(META_TABLE)
            .map_err(|e| io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Read, e))?;
        let persisted = match table
            .get(KEY_STATE_MACHINE)
            .map_err(|e| io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Read, e))?
        {
            Some(guard) => serde_json::from_slice(guard.value()).map_err(|e| {
                io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Read, e)
            })?,
            None => PersistedSm::default(),
        };
        Ok(Self {
            db,
            inner: Arc::new(RwLock::new(persisted)),
            snapshot_seq: Arc::new(RwLock::new(0)),
        })
    }

    pub fn snapshot_state(&self) -> Arc<ClusterState> {
        Arc::clone(&self.inner.read().expect("sm lock").data)
    }

    async fn persist(&self, sm: PersistedSm) -> Result<(), StorageError<u64>> {
        let db = self.db.clone();
        blocking_io(
            openraft::ErrorSubject::StateMachine,
            openraft::ErrorVerb::Write,
            move || {
                let bytes = serde_json::to_vec(&sm).map_err(|e| {
                    io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Write, e)
                })?;
                let txn = db.begin_write().map_err(|e| {
                    io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Write, e)
                })?;
                {
                    let mut table = txn.open_table(META_TABLE).map_err(|e| {
                        io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Write, e)
                    })?;
                    table
                        .insert(KEY_STATE_MACHINE, bytes.as_slice())
                        .map_err(|e| {
                            io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Write, e)
                        })?;
                }
                txn.commit().map_err(|e| {
                    io_err(openraft::ErrorSubject::StateMachine, openraft::ErrorVerb::Write, e)
                })
            },
        )
        .await
    }
}

impl RaftSnapshotBuilder<TypeConfig> for RedbStateMachine {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError<u64>> {
        let sm = self.inner.read().expect("sm lock").clone();
        let seq = {
            let mut seq = self.snapshot_seq.write().expect("seq lock");
            *seq += 1;
            *seq
        };
        let db = self.db.clone();
        blocking_io(
            openraft::ErrorSubject::Snapshot(None),
            openraft::ErrorVerb::Write,
            move || {
                let data = serde_json::to_vec(sm.data.as_ref()).map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                })?;
                let snapshot_id = format!(
                    "{}-{}",
                    sm.last_applied.map(|l| l.index).unwrap_or(0),
                    seq
                );
                let meta = SnapshotMeta {
                    last_log_id: sm.last_applied,
                    last_membership: sm.last_membership,
                    snapshot_id,
                };
                let meta_bytes = serde_json::to_vec(&meta).map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                })?;
                let txn = db.begin_write().map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                })?;
                {
                    let mut table = txn.open_table(META_TABLE).map_err(|e| {
                        io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                    })?;
                    table
                        .insert(KEY_SNAPSHOT_META, meta_bytes.as_slice())
                        .map_err(|e| {
                            io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                        })?;
                    table
                        .insert(KEY_SNAPSHOT_DATA, data.as_slice())
                        .map_err(|e| {
                            io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                        })?;
                }
                txn.commit().map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Write, e)
                })?;
                Ok(Snapshot {
                    meta,
                    snapshot: Box::new(Cursor::new(data)),
                })
            },
        )
        .await
    }
}

impl RaftStateMachine<TypeConfig> for RedbStateMachine {
    type SnapshotBuilder = Self;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogId<u64>>, StoredMembership<u64, openraft::BasicNode>), StorageError<u64>> {
        let sm = self.inner.read().expect("sm lock");
        Ok((sm.last_applied, sm.last_membership.clone()))
    }

    async fn apply<I>(&mut self, entries: I) -> Result<Vec<StateResponse>, StorageError<u64>>
    where
        I: IntoIterator<Item = Entry<TypeConfig>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let mut responses = Vec::new();
        let snapshot_to_persist = {
            let mut sm = self.inner.write().expect("sm lock");
            for entry in entries {
                sm.last_applied = Some(entry.log_id);
                let resp = match entry.payload {
                    EntryPayload::Blank => StateResponse::Applied {
                        providers: sm.data.providers.len(),
                        offloads: sm.data.offloads.len(),
                        workloads: sm.data.workloads.len(),
                    },
                    EntryPayload::Normal(cmd) => Arc::make_mut(&mut sm.data).apply(cmd),
                    EntryPayload::Membership(m) => {
                        sm.last_membership = StoredMembership::new(Some(entry.log_id), m);
                        StateResponse::Applied {
                            providers: sm.data.providers.len(),
                            offloads: sm.data.offloads.len(),
                            workloads: sm.data.workloads.len(),
                        }
                    }
                };
                responses.push(resp);
            }
            sm.clone()
        };
        self.persist(snapshot_to_persist).await?;
        Ok(responses)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }

    async fn begin_receiving_snapshot(&mut self) -> Result<Box<Cursor<Vec<u8>>>, StorageError<u64>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMeta<u64, openraft::BasicNode>,
        snapshot: Box<Cursor<Vec<u8>>>,
    ) -> Result<(), StorageError<u64>> {
        let data: ClusterState = serde_json::from_slice(snapshot.get_ref()).map_err(|e| {
            io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
        })?;
        let updated = PersistedSm {
            last_applied: meta.last_log_id,
            last_membership: meta.last_membership.clone(),
            data: Arc::new(data),
        };
        {
            *self.inner.write().expect("sm lock") = updated.clone();
        }
        self.persist(updated).await
    }

    async fn get_current_snapshot(&mut self) -> Result<Option<Snapshot<TypeConfig>>, StorageError<u64>> {
        let db = self.db.clone();
        blocking_io(
            openraft::ErrorSubject::Snapshot(None),
            openraft::ErrorVerb::Read,
            move || {
                let txn = db.begin_read().map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                })?;
                let table = txn.open_table(META_TABLE).map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                })?;
                if let (Some(meta_guard), Some(data_guard)) = (
                    table.get(KEY_SNAPSHOT_META).map_err(|e| {
                        io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                    })?,
                    table.get(KEY_SNAPSHOT_DATA).map_err(|e| {
                        io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                    })?,
                ) {
                    let meta: SnapshotMeta<u64, openraft::BasicNode> =
                        serde_json::from_slice(meta_guard.value()).map_err(|e| {
                            io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                        })?;
                    return Ok(Some(Snapshot {
                        meta,
                        snapshot: Box::new(Cursor::new(data_guard.value().to_vec())),
                    }));
                }
                let Some(guard) = table.get(KEY_SNAPSHOT).map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                })?
                else {
                    return Ok(None);
                };
                let stored: StoredSnapshot = serde_json::from_slice(guard.value()).map_err(|e| {
                    io_err(openraft::ErrorSubject::Snapshot(None), openraft::ErrorVerb::Read, e)
                })?;
                Ok(Some(Snapshot {
                    meta: stored.meta,
                    snapshot: Box::new(Cursor::new(stored.data)),
                }))
            },
        )
        .await
    }
}
