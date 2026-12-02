//! Checkpoint format, global manifest, and (A5.4) restore logic.

mod checkpoint;
mod manifest;
mod replay;
mod restore;

pub use checkpoint::{
    content_checksum, Checkpoint, CheckpointError, IndividualRecord, RegionChronicleSnapshot,
    RegionalPayload, CHECKPOINT_SCHEMA_VERSION, INFRA_ONLY_SCHEMA_VERSION,
    POPULATION_SCHEMA_VERSION,
};
pub use manifest::{GlobalManifest, RegionCheckpointRef};
pub use replay::{load_checkpoint_readonly, ReplayError};
pub use restore::{restore, verify_region_checkpoint, RestoreError, RestoredRegion};
