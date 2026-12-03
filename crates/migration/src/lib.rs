//! Cross-region migration: boundary-crossing legality and the
//! transaction lifecycle that transfers an individual's ownership from
//! one region to another. The transaction's *decision* state lives in
//! `consensus::ManagementState` (see `protocol`); the individual's
//! actual payload transfers over `transport::ReliableChannel` (see
//! `coordinator`), never through the replicated log.

mod boundary;
mod coordinator;
mod protocol;
mod topology;

pub use boundary::{
    attempt_boundary_crossing, BoundaryConfig, BoundaryError, LandAdjacency, RegionGridLayout,
};
pub use coordinator::{MigrationCoordinator, SourceOutcome};
pub use protocol::{issue_migration_command, MigrationError};
pub use topology::{WaterRoute, WorldTopology};
