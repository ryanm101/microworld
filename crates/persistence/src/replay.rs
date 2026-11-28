use crate::{Checkpoint, CheckpointError};
use std::path::Path;

/// Errors from a read-only replay load. Distinct from [`CheckpointError`]
/// because a replay read can also fail at the filesystem layer (missing
/// file, permission denied), not just at decode.
#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error("failed to read checkpoint file at {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("checkpoint decode failed: {0}")]
    Decode(#[from] CheckpointError),
}

/// Reads and decodes a checkpoint file **strictly read-only**.
///
/// This is the one correctness property historical replay depends on:
/// replaying a past tick must never be able to write, truncate, or
/// otherwise mutate the checkpoint file it reads, and must never block
/// or interfere with a live simulation that is concurrently writing
/// *other* checkpoint files. This function only ever calls
/// [`std::fs::read`] — it has no code path that opens the file for
/// writing, so there is no "accidentally mutates" failure mode to
/// guard against at the call-site level; the guarantee comes from the
/// function's own implementation never containing a write.
pub fn load_checkpoint_readonly(path: &Path) -> Result<Checkpoint, ReplayError> {
    let bytes = std::fs::read(path).map_err(|source| ReplayError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(Checkpoint::from_bytes(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::{CheckpointId, WorldId};
    use std::fs;

    fn sample_checkpoint(tick: u64) -> Checkpoint {
        Checkpoint::new(
            CheckpointId::new(1),
            WorldId::new(7),
            tick,
            vec![1, 2, 3, 4, 5],
        )
    }

    #[test]
    fn a_checkpoint_file_round_trips_through_replay_identically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint.bin");
        let original = sample_checkpoint(42);
        fs::write(&path, original.to_bytes()).unwrap();

        let loaded = load_checkpoint_readonly(&path).unwrap();

        assert_eq!(loaded, original);
    }

    #[test]
    fn replaying_the_same_file_repeatedly_never_changes_its_bytes_or_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint.bin");
        fs::write(&path, sample_checkpoint(10).to_bytes()).unwrap();

        let bytes_before = fs::read(&path).unwrap();
        let mtime_before = fs::metadata(&path).unwrap().modified().unwrap();

        for _ in 0..5 {
            load_checkpoint_readonly(&path).unwrap();
        }

        let bytes_after = fs::read(&path).unwrap();
        let mtime_after = fs::metadata(&path).unwrap().modified().unwrap();

        assert_eq!(
            bytes_before, bytes_after,
            "replay must never mutate the checkpoint file's contents"
        );
        assert_eq!(
            mtime_before, mtime_after,
            "replay must never touch the checkpoint file's mtime (no write syscall at all)"
        );
    }

    #[test]
    fn replaying_a_frozen_snapshot_never_affects_a_concurrently_live_checkpoint() {
        // Models the real property that matters: an operator replaying
        // an old tick must not be able to corrupt, block, or otherwise
        // interfere with the live world's own checkpoint file, which a
        // real simulation keeps overwriting as it advances.
        let dir = tempfile::tempdir().unwrap();
        let frozen_path = dir.path().join("frozen-tick-10.bin");
        let live_path = dir.path().join("live.bin");

        fs::write(&frozen_path, sample_checkpoint(10).to_bytes()).unwrap();
        fs::write(&live_path, sample_checkpoint(10).to_bytes()).unwrap();

        // Replay reads the frozen snapshot.
        let replayed = load_checkpoint_readonly(&frozen_path).unwrap();
        assert_eq!(replayed.captured_tick, 10);

        // The live world keeps advancing independently of the replay read.
        fs::write(&live_path, sample_checkpoint(11).to_bytes()).unwrap();
        let live_now = load_checkpoint_readonly(&live_path).unwrap();
        assert_eq!(
            live_now.captured_tick, 11,
            "live progression must be unaffected by a concurrent replay read"
        );

        // And the frozen snapshot itself is still exactly what it was.
        let frozen_still = load_checkpoint_readonly(&frozen_path).unwrap();
        assert_eq!(frozen_still.captured_tick, 10);
        assert_eq!(frozen_still, replayed);
    }

    #[test]
    fn a_missing_checkpoint_file_produces_a_clean_io_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("does-not-exist.bin");

        let result = load_checkpoint_readonly(&path);

        assert!(matches!(result, Err(ReplayError::Io { .. })));
    }

    #[test]
    fn a_corrupted_checkpoint_file_produces_a_clean_decode_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt.bin");
        let mut bytes = sample_checkpoint(10).to_bytes();
        // Flip a byte in the middle of the body so the trailing CRC-32
        // no longer matches.
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();

        let result = load_checkpoint_readonly(&path);

        assert!(matches!(
            result,
            Err(ReplayError::Decode(
                CheckpointError::ChecksumMismatch { .. }
            ))
        ));
    }

    #[test]
    fn replay_does_not_create_or_delete_any_other_files_in_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint.bin");
        fs::write(&path, sample_checkpoint(10).to_bytes()).unwrap();

        let entries_before: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();

        load_checkpoint_readonly(&path).unwrap();

        let entries_after: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();

        assert_eq!(entries_before, entries_after);
    }
}
