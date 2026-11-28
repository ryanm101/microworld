//! Checkpoint format, global manifest, and (A5.4) restore logic.

mod checkpoint;
mod manifest;

pub use checkpoint::{Checkpoint, CheckpointError, CHECKPOINT_SCHEMA_VERSION};
pub use manifest::{GlobalManifest, RegionCheckpointRef};
