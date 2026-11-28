//! Thin ergonomic client surface over the migration transaction FSM
//! that actually lives in `consensus::type_config::ManagementState`
//! (same pattern as `world_clock::tick`/`world_clock::lifecycle`'s
//! relationship to the rest of that state machine).

use consensus::{ManagementCommand, ManagementResponse, TypeConfig};
use openraft::Raft;

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    /// The command was replicated and applied, but the state machine
    /// rejected it (e.g. an out-of-order transaction step).
    #[error("{0}")]
    Rejected(String),
    /// The command could not even be committed (not leader, network
    /// failure, etc.) — distinct from an application-level rejection.
    #[error("raft request failed: {0}")]
    Raft(String),
}

/// Submits `command` (which must be one of the `ManagementCommand`
/// migration variants) through Raft and translates the outcome.
pub async fn issue_migration_command(
    raft: &Raft<TypeConfig>,
    command: ManagementCommand,
) -> Result<(), MigrationError> {
    let outcome = raft
        .client_write::<tokio::sync::oneshot::error::RecvError>(command)
        .await
        .map_err(|e| MigrationError::Raft(e.to_string()))?;
    match outcome.data {
        ManagementResponse::Ok => Ok(()),
        ManagementResponse::Rejected { reason } => Err(MigrationError::Rejected(reason)),
    }
}
