use crate::type_config::{ManagementResponse, ManagementState, TypeConfig};
use openraft::storage::{LogState, Snapshot, SnapshotMeta};
use openraft::{
    Entry, EntryPayload, LogId, OptionalSend, RaftLogReader, RaftSnapshotBuilder, RaftStorage,
    StorageError, StoredMembership, Vote,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::ops::RangeBounds;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type NodeId = u64;

/// Everything durable about this node's Raft state, minus the in-memory
/// log map (persisted separately, append-only). `durable_path` is `None`
/// for a pure in-memory store (used by openraft's own conformance suite,
/// which doesn't exercise restart).
struct Inner {
    vote: Option<Vote<NodeId>>,
    log: BTreeMap<u64, Entry<TypeConfig>>,
    last_purged_log_id: Option<LogId<NodeId>>,
    last_applied_log: Option<LogId<NodeId>>,
    last_membership: StoredMembership<NodeId, openraft::BasicNode>,
    state_machine: ManagementState,
    current_snapshot: Option<StoredSnapshot>,
    durable_path: Option<PathBuf>,
}

#[derive(Clone)]
struct StoredSnapshot {
    meta: SnapshotMeta<NodeId, openraft::BasicNode>,
    data: Vec<u8>,
}

/// On-disk record format for the minimal durable writer: one line of
/// postcard-encoded bytes (hex) per vote-save or log-append, replayed in
/// order on startup. Not meant to be efficient — A5.1 owns the real
/// durable storage layer; this only has to prove the `RaftStorage`
/// boundary is real and that a process restart recovers state.
#[derive(serde::Serialize, serde::Deserialize)]
enum DurableRecord {
    Vote(Vote<NodeId>),
    Entry(Entry<TypeConfig>),
}

/// `RaftStorage` implementation for Genesis. Combines log + state machine
/// per openraft's classic (non-"storage-v2") trait, wrapped at construction
/// time via `openraft::storage::Adaptor` to satisfy `Raft::new`.
#[derive(Clone)]
pub struct GenesisStorage {
    inner: Arc<Mutex<Inner>>,
}

impl GenesisStorage {
    pub fn new_in_memory() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                vote: None,
                log: BTreeMap::new(),
                last_purged_log_id: None,
                last_applied_log: None,
                last_membership: StoredMembership::default(),
                state_machine: ManagementState::default(),
                current_snapshot: None,
                durable_path: None,
            })),
        }
    }

    /// Opens (creating if absent) a durable store backed by `path`,
    /// replaying any previously persisted vote/log records.
    pub fn open_durable(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut vote = None;
        let mut log = BTreeMap::new();

        if path.exists() {
            let bytes = fs::read(&path)?;
            let mut offset = 0usize;
            while offset < bytes.len() {
                let remaining = &bytes[offset..];
                let (record, consumed) = postcard::take_from_bytes::<DurableRecord>(remaining)
                    .map_err(|e| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("corrupt durable record at offset {offset}: {e}"),
                        )
                    })?;
                match record {
                    DurableRecord::Vote(v) => vote = Some(v),
                    DurableRecord::Entry(entry) => {
                        log.insert(entry.log_id.index, entry);
                    }
                }
                offset += bytes.len() - offset - consumed.len();
            }
        }

        let last_applied_log = None; // state machine isn't persisted by this minimal writer
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                vote,
                log,
                last_purged_log_id: None,
                last_applied_log,
                last_membership: StoredMembership::default(),
                state_machine: ManagementState::default(),
                current_snapshot: None,
                durable_path: Some(path),
            })),
        })
    }

    fn append_durable_record(inner: &Inner, record: &DurableRecord) -> std::io::Result<()> {
        if let Some(path) = &inner.durable_path {
            let bytes = postcard::to_allocvec(record)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            use std::io::Write;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        Ok(())
    }

    /// Test/inspection hook: current replicated application state.
    pub fn management_state(&self) -> ManagementState {
        self.inner.lock().unwrap().state_machine.clone()
    }
}

fn storage_io_error<E: std::fmt::Display>(e: E) -> StorageError<NodeId> {
    StorageError::IO {
        source: openraft::StorageIOError::write(&std::io::Error::other(e.to_string())),
    }
}

impl RaftLogReader<TypeConfig> for GenesisStorage {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + std::fmt::Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<Entry<TypeConfig>>, StorageError<NodeId>> {
        let inner = self.inner.lock().unwrap();
        Ok(inner
            .log
            .range(range)
            .map(|(_, entry)| entry.clone())
            .collect())
    }
}

impl RaftSnapshotBuilder<TypeConfig> for GenesisStorage {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError<NodeId>> {
        let mut inner = self.inner.lock().unwrap();
        let data = postcard::to_allocvec(&inner.state_machine).map_err(storage_io_error)?;
        let meta = SnapshotMeta {
            last_log_id: inner.last_applied_log,
            last_membership: inner.last_membership.clone(),
            snapshot_id: format!(
                "{}-{}",
                inner.last_applied_log.map(|l| l.index).unwrap_or(0),
                inner
                    .last_applied_log
                    .map(|l| l.leader_id.to_string())
                    .unwrap_or_default()
            ),
        };
        let snapshot = StoredSnapshot {
            meta: meta.clone(),
            data: data.clone(),
        };
        inner.current_snapshot = Some(snapshot);
        Ok(Snapshot {
            meta,
            snapshot: Box::new(Cursor::new(data)),
        })
    }
}

impl RaftStorage<TypeConfig> for GenesisStorage {
    type LogReader = Self;
    type SnapshotBuilder = Self;

    async fn save_vote(&mut self, vote: &Vote<NodeId>) -> Result<(), StorageError<NodeId>> {
        let mut inner = self.inner.lock().unwrap();
        inner.vote = Some(*vote);
        Self::append_durable_record(&inner, &DurableRecord::Vote(*vote))
            .map_err(storage_io_error)?;
        Ok(())
    }

    async fn read_vote(&mut self) -> Result<Option<Vote<NodeId>>, StorageError<NodeId>> {
        Ok(self.inner.lock().unwrap().vote)
    }

    async fn get_log_state(&mut self) -> Result<LogState<TypeConfig>, StorageError<NodeId>> {
        let inner = self.inner.lock().unwrap();
        let last_log_id = inner
            .log
            .values()
            .last()
            .map(|e| e.log_id)
            .or(inner.last_purged_log_id);
        Ok(LogState {
            last_purged_log_id: inner.last_purged_log_id,
            last_log_id,
        })
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn append_to_log<I>(&mut self, entries: I) -> Result<(), StorageError<NodeId>>
    where
        I: IntoIterator<Item = Entry<TypeConfig>> + OptionalSend,
    {
        let mut inner = self.inner.lock().unwrap();
        for entry in entries {
            Self::append_durable_record(&inner, &DurableRecord::Entry(entry.clone()))
                .map_err(storage_io_error)?;
            inner.log.insert(entry.log_id.index, entry);
        }
        Ok(())
    }

    async fn delete_conflict_logs_since(
        &mut self,
        log_id: LogId<NodeId>,
    ) -> Result<(), StorageError<NodeId>> {
        let mut inner = self.inner.lock().unwrap();
        inner.log.retain(|index, _| *index < log_id.index);
        Ok(())
    }

    async fn purge_logs_upto(&mut self, log_id: LogId<NodeId>) -> Result<(), StorageError<NodeId>> {
        let mut inner = self.inner.lock().unwrap();
        inner.log.retain(|index, _| *index > log_id.index);
        inner.last_purged_log_id = Some(log_id);
        Ok(())
    }

    async fn last_applied_state(
        &mut self,
    ) -> Result<
        (
            Option<LogId<NodeId>>,
            StoredMembership<NodeId, openraft::BasicNode>,
        ),
        StorageError<NodeId>,
    > {
        let inner = self.inner.lock().unwrap();
        Ok((inner.last_applied_log, inner.last_membership.clone()))
    }

    async fn apply_to_state_machine(
        &mut self,
        entries: &[Entry<TypeConfig>],
    ) -> Result<Vec<ManagementResponse>, StorageError<NodeId>> {
        let mut inner = self.inner.lock().unwrap();
        let mut responses = Vec::with_capacity(entries.len());
        for entry in entries {
            inner.last_applied_log = Some(entry.log_id);
            let response = match &entry.payload {
                EntryPayload::Blank => ManagementResponse::Ok,
                EntryPayload::Normal(command) => inner.state_machine.apply(command),
                EntryPayload::Membership(membership) => {
                    inner.last_membership =
                        StoredMembership::new(Some(entry.log_id), membership.clone());
                    ManagementResponse::Ok
                }
            };
            responses.push(response);
        }
        Ok(responses)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }

    async fn begin_receiving_snapshot(
        &mut self,
    ) -> Result<Box<Cursor<Vec<u8>>>, StorageError<NodeId>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMeta<NodeId, openraft::BasicNode>,
        snapshot: Box<Cursor<Vec<u8>>>,
    ) -> Result<(), StorageError<NodeId>> {
        let data = snapshot.into_inner();
        let state_machine: ManagementState =
            postcard::from_bytes(&data).map_err(storage_io_error)?;
        let mut inner = self.inner.lock().unwrap();
        inner.state_machine = state_machine;
        inner.last_applied_log = meta.last_log_id;
        inner.last_membership = meta.last_membership.clone();
        inner.current_snapshot = Some(StoredSnapshot {
            meta: meta.clone(),
            data,
        });
        Ok(())
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> Result<Option<Snapshot<TypeConfig>>, StorageError<NodeId>> {
        let inner = self.inner.lock().unwrap();
        Ok(inner.current_snapshot.as_ref().map(|s| Snapshot {
            meta: s.meta.clone(),
            snapshot: Box::new(Cursor::new(s.data.clone())),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_config::ManagementCommand;
    use openraft::testing::Suite;
    use openraft::CommittedLeaderId;

    /// openraft's own conformance suite for `RaftStorage` implementations:
    /// membership tracking, vote persistence, log append/truncate/purge,
    /// snapshot build/install — far more exhaustive than anything worth
    /// hand-writing here. If this passes, the storage boundary is sound.
    #[test]
    #[allow(clippy::result_large_err)] // `StorageError` is openraft's type, not ours to shrink
    fn satisfies_openrafts_raftstorage_conformance_suite() -> Result<(), StorageError<NodeId>> {
        Suite::test_all(|| async { GenesisStorage::new_in_memory() })
    }

    fn vote(term: u64, node: NodeId) -> Vote<NodeId> {
        Vote::new(term, node)
    }

    #[tokio::test]
    async fn vote_and_log_entries_survive_a_process_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");

        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            store.save_vote(&vote(3, 1)).await.unwrap();
            let entry = Entry {
                log_id: LogId::new(CommittedLeaderId::new(3, 1), 1),
                payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity { world_id: 42 }),
            };
            store.append_to_log(vec![entry]).await.unwrap();
        } // `store` dropped here — simulates the process exiting.

        let mut restarted = GenesisStorage::open_durable(&path).unwrap();
        assert_eq!(restarted.read_vote().await.unwrap(), Some(vote(3, 1)));
        let state = restarted.get_log_state().await.unwrap();
        assert_eq!(state.last_log_id.unwrap().index, 1);
        let entries = restarted.try_get_log_entries(0..=1).await.unwrap();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn opening_a_durable_store_with_a_corrupted_file_fails_loudly_not_silently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        std::fs::write(&path, b"not a valid postcard record, just garbage bytes").unwrap();

        let result = GenesisStorage::open_durable(&path);
        assert!(
            result.is_err(),
            "a corrupted durable file must be reported as an error, never silently \
             treated as an empty/fresh store"
        );
    }

    #[tokio::test]
    async fn registering_a_region_twice_with_a_different_owner_is_rejected() {
        let mut store = GenesisStorage::new_in_memory();
        let first = Entry {
            log_id: LogId::new(CommittedLeaderId::new(1, 1), 1),
            payload: EntryPayload::Normal(ManagementCommand::RegisterRegion {
                region_id: 1,
                node_id: 10,
            }),
        };
        let responses = store.apply_to_state_machine(&[first]).await.unwrap();
        assert_eq!(responses[0], ManagementResponse::Ok);

        let conflicting = Entry {
            log_id: LogId::new(CommittedLeaderId::new(1, 1), 2),
            payload: EntryPayload::Normal(ManagementCommand::RegisterRegion {
                region_id: 1,
                node_id: 99,
            }),
        };
        let responses = store.apply_to_state_machine(&[conflicting]).await.unwrap();
        assert!(
            matches!(responses[0], ManagementResponse::Rejected { .. }),
            "reassigning an already-owned region to a different node must be rejected, got {:?}",
            responses[0]
        );
        assert_eq!(
            store.management_state().regions.get(&1),
            Some(&10),
            "the rejected command must not have mutated the existing assignment"
        );
    }
}
