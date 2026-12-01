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
use std::path::Path;
use std::sync::{Arc, Mutex};

type NodeId = u64;

/// Everything durable about this node's Raft state, minus the in-memory
/// log map (persisted separately, append-only). `durable_file` is `None`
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
    /// Kept open for the process's whole lifetime once `open_durable`
    /// establishes it, instead of `append_durable_record` re-opening the
    /// file on every single write. Re-opening was measured costing real
    /// sustained CPU/disk-I/O on a live cluster: ~50 open+fsync+close
    /// cycles/sec per node at a 10-tick/sec authorized rate, entirely
    /// from filesystem path resolution and inode lookup repeated on
    /// every write that a single long-lived handle makes unnecessary —
    /// the durability guarantee only needs the `fsync`, not the reopen.
    durable_file: Option<fs::File>,
}

#[derive(Clone)]
struct StoredSnapshot {
    meta: SnapshotMeta<NodeId, openraft::BasicNode>,
    data: Vec<u8>,
}

/// On-disk record format for the minimal durable writer: one line of
/// postcard-encoded bytes (hex) per vote-save, log-append, or state
/// machine apply, replayed in order on startup. Not meant to be
/// efficient — A5.1 owns the real durable storage layer; this only has
/// to prove the `RaftStorage` boundary is real and that a process
/// restart recovers state.
///
/// `Applied` matters more than it looks: commit status is runtime-
/// derived (quorum agreement), not a property stored per log entry, so
/// after a *full cluster* restart there's no leader around to tell a
/// node what was previously committed. Without durably recording the
/// state machine's own progress, a restarted node's log replays fine
/// but its applied `ManagementState` silently resets to default — a gap
/// the A5.7 capstone demo (full stop -> restart -> resume) exists
/// specifically to catch, and did.
#[derive(serde::Serialize, serde::Deserialize)]
enum DurableRecord {
    Vote(Vote<NodeId>),
    Entry(Entry<TypeConfig>),
    Applied {
        last_applied_log: Option<LogId<NodeId>>,
        last_membership: StoredMembership<NodeId, openraft::BasicNode>,
        state_machine: Box<ManagementState>,
    },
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
                durable_file: None,
            })),
        }
    }

    /// Opens (creating if absent) a durable store backed by `path`,
    /// replaying any previously persisted vote/log records.
    pub fn open_durable(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut vote = None;
        let mut log = BTreeMap::new();
        let mut last_applied_log = None;
        let mut last_membership = StoredMembership::default();
        let mut state_machine = ManagementState::default();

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
                    // The latest `Applied` record found wins — it's a
                    // summary of everything applied up to that point,
                    // not an incremental delta, so there's no need to
                    // replay older ones first.
                    DurableRecord::Applied {
                        last_applied_log: applied_log,
                        last_membership: membership,
                        state_machine: sm,
                    } => {
                        last_applied_log = applied_log;
                        last_membership = membership;
                        state_machine = *sm;
                    }
                }
                offset += bytes.len() - offset - consumed.len();
            }
        }

        // Opened once here and kept for the store's whole lifetime —
        // see `Inner::durable_file`'s doc comment for why.
        let durable_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;

        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                vote,
                log,
                last_purged_log_id: None,
                last_applied_log,
                last_membership,
                state_machine,
                current_snapshot: None,
                durable_file: Some(durable_file),
            })),
        })
    }

    fn append_durable_record(inner: &mut Inner, record: &DurableRecord) -> std::io::Result<()> {
        if let Some(file) = &mut inner.durable_file {
            let bytes = postcard::to_allocvec(record)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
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

    /// True if this store already holds persisted Raft state (a saved
    /// vote and/or a non-empty log) from a previous run. A `--bootstrap`
    /// node must check this before calling `Raft::initialize` — openraft
    /// correctly refuses to re-initialize a cluster that already has
    /// committed entries, so blindly calling `initialize` on every
    /// startup crashes any node that's ever been part of a cluster
    /// before, including on an ordinary restart with its disk intact.
    pub fn has_existing_state(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.vote.is_some() || !inner.log.is_empty()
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
        Self::append_durable_record(&mut inner, &DurableRecord::Vote(*vote))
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
            Self::append_durable_record(&mut inner, &DurableRecord::Entry(entry.clone()))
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
        if !entries.is_empty() {
            // One durable summary record per batch — not persisting this
            // is exactly the gap that silently resets a restarted node's
            // ManagementState to default (see `DurableRecord::Applied`'s
            // doc comment).
            let record = DurableRecord::Applied {
                last_applied_log: inner.last_applied_log,
                last_membership: inner.last_membership.clone(),
                state_machine: Box::new(inner.state_machine.clone()),
            };
            Self::append_durable_record(&mut inner, &record).map_err(storage_io_error)?;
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
    fn a_fresh_store_has_no_existing_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        let store = GenesisStorage::open_durable(&path).unwrap();
        assert!(
            !store.has_existing_state(),
            "a brand-new store with no prior run must report no existing state, \
             so a --bootstrap node correctly calls initialize() on a true first start"
        );
    }

    #[tokio::test]
    async fn a_store_with_a_saved_vote_reports_existing_state_even_with_no_log_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            store.save_vote(&vote(1, 1)).await.unwrap();
        }
        let restarted = GenesisStorage::open_durable(&path).unwrap();
        assert!(
            restarted.has_existing_state(),
            "a saved vote alone (no log entries yet) still means this node has \
             participated in the cluster before and must not be re-initialized"
        );
    }

    #[tokio::test]
    async fn a_store_with_log_entries_reports_existing_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            let entry = Entry {
                log_id: LogId::new(CommittedLeaderId::new(1, 1), 1),
                payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity { world_id: 1 }),
            };
            store.append_to_log(vec![entry]).await.unwrap();
        }
        let restarted = GenesisStorage::open_durable(&path).unwrap();
        assert!(
            restarted.has_existing_state(),
            "a non-empty log from a previous run must be detected, this is the \
             exact case that crashed a full-cluster restart with --bootstrap"
        );
    }

    #[tokio::test]
    async fn applied_state_machine_progress_survives_a_process_restart() {
        // This is the gap the A5.7 capstone demo caught: without a
        // durably persisted `Applied` record, a restarted node's log
        // replays fine but its applied `ManagementState` silently
        // resets to default, since commit status can't be re-derived
        // from the log alone without a running leader.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");

        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            let entry = Entry {
                log_id: LogId::new(CommittedLeaderId::new(5, 1), 1),
                payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity { world_id: 77 }),
            };
            store.append_to_log(vec![entry.clone()]).await.unwrap();
            store.apply_to_state_machine(&[entry]).await.unwrap();
        } // dropped — simulates the process (and the whole cluster) stopping.

        let restarted = GenesisStorage::open_durable(&path).unwrap();
        assert_eq!(restarted.management_state().world_id, Some(77));
        let (last_applied, _) = {
            let mut s = restarted.clone();
            RaftStorage::last_applied_state(&mut s).await.unwrap()
        };
        assert_eq!(last_applied.map(|l| l.index), Some(1));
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
