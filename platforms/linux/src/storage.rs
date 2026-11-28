use platform_api::{Storage, StorageError};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Durable filesystem storage. "Durable" here means: write the new
/// content to a sibling temp file, `fsync` that file's contents, rename
/// it over the destination (atomic on the same filesystem), then
/// `fsync` the parent directory so the rename itself survives a power
/// loss — an atomic rename alone only protects against *content*
/// corruption, not against the directory entry update being lost.
pub struct FilesystemStorage {
    root: PathBuf,
}

impl FilesystemStorage {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn resolve(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn temp_path_for(destination: &Path) -> PathBuf {
        let mut temp = destination.as_os_str().to_owned();
        temp.push(".tmp");
        PathBuf::from(temp)
    }

    fn io_error(path: &str, err: std::io::Error) -> StorageError {
        StorageError::Io {
            path: path.to_string(),
            message: err.to_string(),
        }
    }
}

impl Storage for FilesystemStorage {
    fn read(&self, path: &str) -> Result<Vec<u8>, StorageError> {
        let full_path = self.resolve(path);
        fs::read(&full_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                StorageError::NotFound {
                    path: path.to_string(),
                }
            } else {
                Self::io_error(path, err)
            }
        })
    }

    fn write_atomic(&mut self, path: &str, data: &[u8]) -> Result<(), StorageError> {
        let destination = self.resolve(path);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|err| Self::io_error(path, err))?;
        }
        let temp = Self::temp_path_for(&destination);

        let mut file = File::create(&temp).map_err(|err| Self::io_error(path, err))?;
        file.write_all(data)
            .map_err(|err| Self::io_error(path, err))?;
        file.sync_all().map_err(|err| Self::io_error(path, err))?;
        drop(file);

        fs::rename(&temp, &destination).map_err(|err| Self::io_error(path, err))?;

        if let Some(parent) = destination.parent() {
            let parent_handle = File::open(parent).map_err(|err| Self::io_error(path, err))?;
            parent_handle
                .sync_all()
                .map_err(|err| Self::io_error(path, err))?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "genesis-storage-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_then_read_round_trips_exact_bytes() {
        let root = temp_dir("roundtrip");
        let mut storage = FilesystemStorage::new(&root);
        storage
            .write_atomic("checkpoint.bin", b"hello durable world")
            .unwrap();
        assert_eq!(
            storage.read("checkpoint.bin").unwrap(),
            b"hello durable world"
        );
    }

    #[test]
    fn reading_a_path_that_was_never_written_returns_not_found() {
        let root = temp_dir("missing");
        let storage = FilesystemStorage::new(&root);
        let result = storage.read("never-written.bin");
        assert!(matches!(result, Err(StorageError::NotFound { .. })));
    }

    #[test]
    fn overwriting_replaces_content_and_leaves_no_temp_file_behind() {
        let root = temp_dir("overwrite");
        let mut storage = FilesystemStorage::new(&root);
        storage.write_atomic("state.bin", b"version one").unwrap();
        storage.write_atomic("state.bin", b"version two").unwrap();
        assert_eq!(storage.read("state.bin").unwrap(), b"version two");
        assert!(
            !root.join("state.bin.tmp").exists(),
            "a leftover .tmp file means the rename step did not actually run to completion"
        );
    }

    #[test]
    fn a_write_interrupted_before_the_rename_never_becomes_visible_to_readers() {
        // Simulates a crash between "temp file written" and "renamed into
        // place": the real path never gets created, so a reader must see
        // NotFound, never the half-written temp content.
        let root = temp_dir("interrupted-new");
        let storage = FilesystemStorage::new(&root);
        fs::write(
            root.join("state.bin.tmp"),
            b"partial garbage, never renamed",
        )
        .unwrap();

        let result = storage.read("state.bin");
        assert!(
            matches!(result, Err(StorageError::NotFound { .. })),
            "a reader must never observe the orphaned temp file's content as if it were the real path"
        );
    }

    #[test]
    fn a_write_interrupted_before_the_rename_leaves_the_previous_value_intact() {
        // Same crash point as above, but this time a prior committed
        // value already existed — the interrupted overwrite must not
        // corrupt or replace it.
        let root = temp_dir("interrupted-overwrite");
        let mut storage = FilesystemStorage::new(&root);
        storage
            .write_atomic("state.bin", b"the real, committed value")
            .unwrap();
        fs::write(
            root.join("state.bin.tmp"),
            b"partial garbage from an interrupted write",
        )
        .unwrap();

        let result = storage.read("state.bin").unwrap();
        assert_eq!(
            result, b"the real, committed value",
            "an orphaned temp file from an interrupted write must never clobber the last durably committed value"
        );
    }
}
