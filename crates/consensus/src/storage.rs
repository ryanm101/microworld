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
/// log map (persisted separately, append-only). `durable_file` is `None`
/// for a pure in-memory store (used by openraft's own conformance suite,
/// which doesn't exercise restart).
struct Inner {
    vote: Option<Vote<NodeId>>,
    log: BTreeMap<u64, Entry<TypeConfig>>,
    /// Must be restored from the durable file on `open_durable` (via
    /// `DurableRecord::Applied`'s own field of the same name), never
    /// just reset to `None` — a real bug this comment replaces:
    /// `compact_durable_file` genuinely removes every log entry at or
    /// below the purge point from both `log` and the on-disk file, but
    /// until this was persisted and restored, a restart threw this
    /// field away and reopened with `None` regardless, so
    /// `get_log_state()` reported "nothing has ever been purged" to
    /// openraft while the log's own earliest entry was *not* index 0 —
    /// openraft's own defensive storage check (correctly) treats that
    /// combination as corruption (`LogIndexNotFound { want: 0, got:
    /// None }`) and refuses to construct a `Raft` at all. Confirmed as
    /// the real cause of a live cluster crash-looping on every single
    /// restart once compaction had run at least once, not a disk-level
    /// corruption or an interrupted-write issue.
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
    /// Needed by `compact_durable_file` to write a temp file alongside
    /// the real one and atomically rename over it — `None` exactly
    /// when `durable_file` is `None` (the in-memory-only store).
    durable_path: Option<PathBuf>,
    /// See [`FsyncPolicy`]. Writes are always `write_all`'d; only the
    /// `fsync` is ever skipped.
    fsync_policy: FsyncPolicy,
    /// Writes since the last `fsync`, reset to 0 every time one
    /// actually happens.
    writes_since_fsync: u32,
}

/// How often `append_durable_record` calls `fsync` relative to how
/// often it writes. On a filesystem backed by real NAND/NOR flash
/// (an SD card or the chip's own flash, as opposed to a Linux host's
/// SSD/disk-cache-backed filesystem), every `fsync` is a real
/// program/erase cycle against a medium with finite write endurance —
/// at a sustained ~10 Raft-committed entries/sec, fsync-per-write means
/// ~10 flash writes/sec, forever, on every voter.
///
/// `EveryWrite` (the default, used by `open_durable`) preserves the
/// strictest possible durability and is what every existing test in
/// this crate assumes — unchanged behavior for the current Linux
/// dev/deployment target. `EveryNWrites` trades a bounded window of
/// at-risk entries (at most `n - 1` of the most recent writes, lost
/// only if the process crashes/loses power *before* the next scheduled
/// fsync) for roughly `n`-times-fewer flash program/erase cycles —
/// genuinely reasonable here specifically because this is a replicated
/// Raft log: losing the unflushed tail on *one* node after a crash is
/// recovered automatically by replication from the other voters, not a
/// cluster-wide durability loss, the way it would be for a
/// single-writer database.
///
/// Either way, a crash mid-write never corrupts anything already
/// fsynced: `open_durable`'s replay tolerates an incomplete trailing
/// record (exactly what a crash *before* the next fsync produces) by
/// discarding it and keeping everything before it, while still failing
/// loudly on corruption anywhere else in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsyncPolicy {
    EveryWrite,
    EveryNWrites(std::num::NonZeroU32),
}

impl FsyncPolicy {
    fn should_fsync_now(self, writes_since_fsync: u32) -> bool {
        match self {
            FsyncPolicy::EveryWrite => true,
            FsyncPolicy::EveryNWrites(n) => writes_since_fsync >= n.get(),
        }
    }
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
        /// `Inner::last_purged_log_id` at the time this record was
        /// written — see that field's own doc comment for why this
        /// must be restored on replay, not just reset to `None`.
        last_purged_log_id: Option<LogId<NodeId>>,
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
                durable_path: None,
                fsync_policy: FsyncPolicy::EveryWrite,
                writes_since_fsync: 0,
            })),
        }
    }

    /// Opens (creating if absent) a durable store backed by `path`,
    /// replaying any previously persisted vote/log records. Fsyncs on
    /// every write — see [`open_durable_with_fsync_policy`] to trade
    /// that for fewer flash program/erase cycles on write-endurance-
    /// limited storage.
    ///
    /// [`open_durable_with_fsync_policy`]: Self::open_durable_with_fsync_policy
    pub fn open_durable(path: impl AsRef<Path>) -> std::io::Result<Self> {
        Self::open_durable_with_fsync_policy(path, FsyncPolicy::EveryWrite)
    }

    /// Like [`open_durable`](Self::open_durable), but with an explicit
    /// [`FsyncPolicy`] — see its doc comment for the flash-wear
    /// trade-off this controls.
    pub fn open_durable_with_fsync_policy(
        path: impl AsRef<Path>,
        fsync_policy: FsyncPolicy,
    ) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut vote = None;
        let mut log = BTreeMap::new();
        let mut last_applied_log = None;
        let mut last_membership = StoredMembership::default();
        let mut state_machine = ManagementState::default();
        let mut last_purged_log_id = None;

        if path.exists() {
            let bytes = fs::read(&path)?;
            let mut offset = 0usize;
            while offset < bytes.len() {
                let remaining = &bytes[offset..];
                let record = match postcard::take_from_bytes::<DurableRecord>(remaining) {
                    Ok((record, consumed)) => {
                        offset += bytes.len() - offset - consumed.len();
                        record
                    }
                    // Only this specific error — "ran out of bytes mid-
                    // record" — is tolerated, and only because it can
                    // only ever happen on the LAST record attempted (the
                    // loop is sequential): it's the exact signature of a
                    // write that was `write_all`'d but never reached by
                    // the next `fsync` before a crash/power-loss, which
                    // a batched fsync policy (see `fsync_every_n_writes`)
                    // makes possible by design, not a bug to mask. Every
                    // record before this one already parsed successfully
                    // and is kept; this one and anything after it (there
                    // is nothing after it, by construction) are dropped.
                    // Any *other* decode error still fails loudly below —
                    // this must never widen into "ignore any corruption
                    // near the end of the file."
                    Err(postcard::Error::DeserializeUnexpectedEnd) => {
                        eprintln!(
                            "consensus storage: durable file has an incomplete trailing \
                             record at offset {offset} (likely an unfsynced write cut off \
                             by a crash/power-loss) — discarding it, keeping the \
                             {offset} bytes of fully-written records before it"
                        );
                        break;
                    }
                    Err(e) => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("corrupt durable record at offset {offset}: {e}"),
                        ));
                    }
                };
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
                        last_purged_log_id: purged,
                    } => {
                        last_applied_log = applied_log;
                        last_membership = membership;
                        state_machine = *sm;
                        last_purged_log_id = purged;
                    }
                }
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
                last_purged_log_id,
                last_applied_log,
                last_membership,
                state_machine,
                current_snapshot: None,
                durable_file: Some(durable_file),
                durable_path: Some(path),
                fsync_policy,
                writes_since_fsync: 0,
            })),
        })
    }

    /// Serializes a `DurableRecord`, mapping the (extremely unlikely)
    /// encoding failure to an `io::Error` so callers can use `?`
    /// uniformly alongside real I/O errors.
    fn encode_durable_record(record: &DurableRecord) -> std::io::Result<Vec<u8>> {
        postcard::to_allocvec(record)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    fn append_durable_record(inner: &mut Inner, record: &DurableRecord) -> std::io::Result<()> {
        if let Some(file) = &mut inner.durable_file {
            let bytes = Self::encode_durable_record(record)?;
            use std::io::Write;
            file.write_all(&bytes)?;
            inner.writes_since_fsync += 1;
            if inner.fsync_policy.should_fsync_now(inner.writes_since_fsync) {
                file.sync_all()?;
                inner.writes_since_fsync = 0;
            }
        }
        Ok(())
    }

    /// Rewrites the durable file from scratch, keeping only what's
    /// needed to reconstruct current state on replay: the current vote,
    /// a fresh `Applied` summary (replacing the need to ever replay
    /// anything at or below the last purge point), and whatever log
    /// entries remain in `inner.log` after purging. Called right after
    /// `purge_logs_upto` shrinks the in-memory log — without this, the
    /// file is pure append-only forever: every vote/entry/apply ever
    /// written stays on disk even after openraft has long since
    /// snapshotted past it, so a long-running cluster's startup replay
    /// cost and disk usage both grow without bound (confirmed in
    /// production: 37MB on one node after ~100k ticks, all of it
    /// already-purged history).
    ///
    /// Crash-safe by construction: written to a temp file first,
    /// fsync'd, then atomically renamed over the real path (same
    /// filesystem/directory, so the rename is atomic) — a crash
    /// mid-compaction leaves either the untouched original file or the
    /// complete new one, never a partial/corrupt hybrid. The file
    /// handle in `Inner` is then replaced with a fresh one opened on
    /// the just-renamed file: a stale handle from before the rename
    /// still refers to the old (now-unlinked) inode, and would
    /// otherwise keep appending into a file nobody can see instead of
    /// the one actually at that path.
    ///
    /// Runs synchronously under `Inner`'s mutex (called from
    /// `purge_logs_upto`, which already holds the lock) — every other
    /// storage method on this node blocks for the duration. Fine today:
    /// purges are infrequent and `inner.log` at purge time only ever
    /// holds the small number of not-yet-applied entries, so the
    /// write+fsync+rename this does is small and fast. Would need
    /// revisiting (e.g. building the buffer before taking the lock, or
    /// a different snapshot/purge cadence) if either of those stops
    /// being true.
    fn compact_durable_file(inner: &mut Inner) -> std::io::Result<()> {
        let Some(path) = inner.durable_path.clone() else {
            return Ok(());
        };

        let mut buffer = Vec::new();
        if let Some(vote) = inner.vote {
            buffer.extend(Self::encode_durable_record(&DurableRecord::Vote(vote))?);
        }
        buffer.extend(Self::encode_durable_record(&DurableRecord::Applied {
            last_applied_log: inner.last_applied_log,
            last_membership: inner.last_membership.clone(),
            state_machine: Box::new(inner.state_machine.clone()),
            last_purged_log_id: inner.last_purged_log_id,
        })?);
        for entry in inner.log.values() {
            buffer.extend(Self::encode_durable_record(&DurableRecord::Entry(entry.clone()))?);
        }

        let tmp_path = PathBuf::from(format!("{}.compacting", path.display()));
        {
            use std::io::Write;
            let mut tmp_file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp_path)?;
            tmp_file.write_all(&buffer)?;
            tmp_file.sync_all()?;
        }
        fs::rename(&tmp_path, &path)?;

        // Deliberately `.unwrap_or_else(panic!)`, not `?`: by this point
        // the rename has already succeeded, so `inner.durable_file` still
        // holds a handle to the just-renamed-away (now-unlinked) inode.
        // If reopening the real path failed and this returned a
        // recoverable error instead, every subsequent
        // `append_durable_record` call would keep "succeeding" — write +
        // fsync on an already-open fd never notices the path moved out
        // from under it — while silently writing into a file nothing can
        // ever read back. That's a worse outcome than crashing: the
        // process needs a restart (which re-establishes the handle via
        // `open_durable`) to recover either way, and this makes that
        // happen immediately instead of after an unknown amount of
        // silently-lost durability. Same fail-loudly philosophy as
        // `verify_local_checkpoint_or_die` in region-node.
        let fresh_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap_or_else(|e| {
                panic!(
                    "durable log compacted successfully but reopening {path:?} \
                     afterwards failed ({e}) -- continuing would silently write \
                     future records into an orphaned file; restarting the \
                     process is the only safe recovery"
                )
            });
        inner.durable_file = Some(fresh_file);
        // The rewrite itself was fsync'd above, so nothing is pending
        // against the fresh file yet regardless of the batching policy.
        inner.writes_since_fsync = 0;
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
        Self::compact_durable_file(&mut inner).map_err(storage_io_error)?;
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
                last_purged_log_id: inner.last_purged_log_id,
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

    #[tokio::test]
    async fn purging_logs_compacts_the_durable_file_dropping_purged_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        let mut store = GenesisStorage::open_durable(&path).unwrap();
        store.save_vote(&vote(1, 1)).await.unwrap();
        for index in 1..=5u64 {
            let entry = Entry {
                log_id: LogId::new(CommittedLeaderId::new(1, 1), index),
                payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity {
                    world_id: index,
                }),
            };
            store.append_to_log(vec![entry]).await.unwrap();
        }
        let size_before_purge = std::fs::metadata(&path).unwrap().len();

        store
            .purge_logs_upto(LogId::new(CommittedLeaderId::new(1, 1), 3))
            .await
            .unwrap();

        let size_after_purge = std::fs::metadata(&path).unwrap().len();
        assert!(
            size_after_purge < size_before_purge,
            "compaction should shrink the file: before={size_before_purge} after={size_after_purge}"
        );
        assert!(
            store.try_get_log_entries(1..=3).await.unwrap().is_empty(),
            "purged entries must be gone from the live log"
        );
        assert_eq!(
            store.try_get_log_entries(4..=5).await.unwrap().len(),
            2,
            "entries past the purge point must survive"
        );
    }

    #[tokio::test]
    async fn compacted_state_survives_a_process_restart_using_only_the_rewritten_file() {
        // The whole point of compaction: everything needed to
        // reconstruct state after a purge must come from the rewritten
        // file alone, since the purged records are genuinely gone from
        // disk, not just logically ignored.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            store.save_vote(&vote(2, 1)).await.unwrap();
            for index in 1..=5u64 {
                let entry = Entry {
                    log_id: LogId::new(CommittedLeaderId::new(2, 1), index),
                    payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity {
                        world_id: index,
                    }),
                };
                store.append_to_log(vec![entry]).await.unwrap();
            }
            store
                .purge_logs_upto(LogId::new(CommittedLeaderId::new(2, 1), 3))
                .await
                .unwrap();
        } // dropped — simulates the process exiting right after compaction.

        let mut restarted = GenesisStorage::open_durable(&path).unwrap();
        assert_eq!(restarted.read_vote().await.unwrap(), Some(vote(2, 1)));
        assert!(restarted.try_get_log_entries(1..=3).await.unwrap().is_empty());
        assert_eq!(restarted.try_get_log_entries(4..=5).await.unwrap().len(), 2);
    }

    /// Regression guard for a real production incident: a node that
    /// restarts after at least one purge/compaction cycle must report a
    /// `get_log_state()` that openraft's own defensive storage check
    /// accepts — specifically, `last_purged_log_id` must survive the
    /// restart, not silently reset to `None` while the log's earliest
    /// surviving entry is still above index 0. Before this was fixed,
    /// every restart after any purge hit `Raft::new()`'s defensive
    /// `LogIndexNotFound { want: 0, got: None }` panic unconditionally —
    /// confirmed live on a 10-node deployment, where it took down the
    /// entire cluster (one node's crash cascaded into every other
    /// node's peer-resolution failing in turn).
    #[tokio::test]
    async fn last_purged_log_id_survives_a_restart_so_get_log_state_stays_consistent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            for index in 1..=5u64 {
                let entry = Entry {
                    log_id: LogId::new(CommittedLeaderId::new(1, 1), index),
                    payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity {
                        world_id: index,
                    }),
                };
                store.append_to_log(vec![entry]).await.unwrap();
            }
            store
                .purge_logs_upto(LogId::new(CommittedLeaderId::new(1, 1), 3))
                .await
                .unwrap();
        } // dropped — simulates the process exiting right after compaction.

        let mut restarted = GenesisStorage::open_durable(&path).unwrap();
        let state = restarted.get_log_state().await.unwrap();
        assert_eq!(
            state.last_purged_log_id,
            Some(LogId::new(CommittedLeaderId::new(1, 1), 3)),
            "last_purged_log_id must be restored from the durable file, not reset to None"
        );
        // The real defensive invariant openraft checks: if the log's
        // earliest surviving entry isn't index 0, last_purged_log_id
        // must explain why — never both "nothing purged" and "index 0
        // missing" at once.
        assert!(
            restarted.try_get_log_entries(0..=0).await.unwrap().is_empty(),
            "index 0 was purged, so it must not appear as a live entry"
        );
        assert!(
            state.last_purged_log_id.is_some(),
            "a missing index 0 with no purge record is exactly the inconsistency that made \
             Raft::new() panic in production"
        );
    }

    /// Regression guard for the actual production bug (37MB on one node
    /// after ~100k ticks): the durable file's size must track the
    /// *current* un-purged log, not the *cumulative* number of
    /// append/purge cycles a long-running process has ever done. A
    /// future change that silently drops the `compact_durable_file`
    /// call from `purge_logs_upto` (or otherwise breaks compaction)
    /// would make this test fail, not just the correctness tests above
    /// — those would still pass even with pure unbounded appending,
    /// since they only check content, not size.
    #[tokio::test]
    async fn repeated_purge_cycles_keep_the_file_bounded_not_growing_with_total_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        let mut store = GenesisStorage::open_durable(&path).unwrap();
        store.save_vote(&vote(1, 1)).await.unwrap();

        let mut next_index = 1u64;
        for _cycle in 0..50 {
            let mut entries = Vec::new();
            for _ in 0..10 {
                entries.push(Entry {
                    log_id: LogId::new(CommittedLeaderId::new(1, 1), next_index),
                    payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity {
                        world_id: next_index,
                    }),
                });
                next_index += 1;
            }
            store.append_to_log(entries).await.unwrap();
            // Keep only the last 2 entries live, same as a real snapshot
            // policy purging everything the snapshot already covers.
            store
                .purge_logs_upto(LogId::new(CommittedLeaderId::new(1, 1), next_index - 3))
                .await
                .unwrap();
        }

        // 50 cycles * 10 entries/cycle = 500 entries ever written in
        // this process's lifetime, but only 2 are ever live at once.
        // Pure unbounded appending would make this file grow with the
        // full 500; compaction keeps it proportional to the ~2 live.
        let final_size = std::fs::metadata(&path).unwrap().len();
        assert!(
            final_size < 2_000,
            "durable file grew to {final_size} bytes after 50 purge cycles — \
             compaction is not keeping it bounded (expected well under 2000 \
             bytes for ~2 live entries + vote + summary)"
        );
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
    fn should_fsync_now_is_always_true_for_every_write_policy() {
        let policy = FsyncPolicy::EveryWrite;
        for writes_since_fsync in 1..=5 {
            assert!(policy.should_fsync_now(writes_since_fsync));
        }
    }

    #[test]
    fn should_fsync_now_fires_only_on_every_nth_write_for_batched_policy() {
        // Mirrors exactly how append_durable_record uses this: the
        // counter resets to 0 every time should_fsync_now returns true,
        // not just increments forever.
        let policy = FsyncPolicy::EveryNWrites(std::num::NonZeroU32::new(3).unwrap());
        let mut writes_since_fsync = 0u32;
        let mut fired = Vec::new();
        for _ in 1..=6 {
            writes_since_fsync += 1;
            let should_fsync = policy.should_fsync_now(writes_since_fsync);
            fired.push(should_fsync);
            if should_fsync {
                writes_since_fsync = 0;
            }
        }
        assert_eq!(
            fired,
            vec![false, false, true, false, false, true],
            "must fsync on exactly the 3rd and 6th write, not any other"
        );
    }

    #[tokio::test]
    async fn batched_fsync_policy_still_persists_every_write_across_a_clean_restart() {
        // The batching only ever changes *when* fsync happens, never
        // whether a write is durable after a clean shutdown (as opposed
        // to a crash) -- `append_durable_record` always `write_all`s
        // regardless of the policy, and the file is dropped (closing
        // it, which the OS flushes) at the end of this scope either
        // way.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        let policy = FsyncPolicy::EveryNWrites(std::num::NonZeroU32::new(3).unwrap());
        {
            let mut store = GenesisStorage::open_durable_with_fsync_policy(&path, policy).unwrap();
            store.save_vote(&vote(1, 1)).await.unwrap();
            // Two entries: fewer than the batch size, so neither
            // individually triggers an fsync under this policy -- yet
            // both must still be there after a clean reopen.
            for index in 1..=2u64 {
                let entry = Entry {
                    log_id: LogId::new(CommittedLeaderId::new(1, 1), index),
                    payload: EntryPayload::Normal(ManagementCommand::SetWorldIdentity {
                        world_id: index,
                    }),
                };
                store.append_to_log(vec![entry]).await.unwrap();
            }
        }

        let mut restarted = GenesisStorage::open_durable(&path).unwrap();
        assert_eq!(restarted.read_vote().await.unwrap(), Some(vote(1, 1)));
        assert_eq!(restarted.try_get_log_entries(1..=2).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_truncated_trailing_record_is_discarded_not_treated_as_fatal_corruption() {
        // Simulates exactly what a crash/power-loss *before* a scheduled
        // (batched) fsync produces: one complete, valid record, followed
        // by a write that never fully landed. This must open
        // successfully and keep the complete record -- the whole reason
        // FsyncPolicy::EveryNWrites is safe to use at all.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("consensus.durable");
        {
            let mut store = GenesisStorage::open_durable(&path).unwrap();
            store.save_vote(&vote(1, 1)).await.unwrap();
        }
        // Append a couple of bytes that look like the start of another
        // postcard-encoded record but cut off mid-way -- an incomplete
        // write, not a complete-but-wrong one.
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(&[0x01, 0x02]).unwrap();
        }

        let mut restarted = GenesisStorage::open_durable(&path).unwrap();
        assert_eq!(
            restarted.read_vote().await.unwrap(),
            Some(vote(1, 1)),
            "the complete record before the truncated tail must survive"
        );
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
