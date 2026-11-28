//! Checkpoint format and (later in A5) global manifest / restore logic.

mod checkpoint;

pub use checkpoint::{Checkpoint, CheckpointError, CHECKPOINT_SCHEMA_VERSION};
