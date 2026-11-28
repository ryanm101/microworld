#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    #[error("object not found at path {path:?}")]
    NotFound { path: String },
    #[error("io failure at path {path:?}: {message}")]
    Io { path: String, message: String },
}

/// Platform-independent durable storage boundary. Implementations must
/// define what "durable" means for their medium (see each impl's docs);
/// an atomic rename alone is not assumed sufficient to survive power
/// loss on every filesystem.
pub trait Storage {
    fn read(&self, path: &str) -> Result<Vec<u8>, StorageError>;
    fn write_atomic(&mut self, path: &str, data: &[u8]) -> Result<(), StorageError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A minimal mock proving the trait is actually implementable and
    /// usable as a trait object, not just definable.
    struct InMemoryStorage {
        objects: HashMap<String, Vec<u8>>,
    }

    impl Storage for InMemoryStorage {
        fn read(&self, path: &str) -> Result<Vec<u8>, StorageError> {
            self.objects
                .get(path)
                .cloned()
                .ok_or_else(|| StorageError::NotFound {
                    path: path.to_string(),
                })
        }

        fn write_atomic(&mut self, path: &str, data: &[u8]) -> Result<(), StorageError> {
            self.objects.insert(path.to_string(), data.to_vec());
            Ok(())
        }
    }

    #[test]
    fn a_mock_storage_round_trips_written_data() {
        let mut storage = InMemoryStorage {
            objects: HashMap::new(),
        };
        storage.write_atomic("world.toml", b"hello").unwrap();
        assert_eq!(storage.read("world.toml").unwrap(), b"hello");
    }

    #[test]
    fn reading_a_missing_path_returns_not_found_not_a_panic() {
        let storage = InMemoryStorage {
            objects: HashMap::new(),
        };
        let result = storage.read("does-not-exist");
        assert!(matches!(result, Err(StorageError::NotFound { .. })));
    }
}
