//! Tick authorization + global tick barrier (A4.1). The actual barrier
//! logic — the accept/reject rules for `AckTick` — lives in
//! `consensus::type_config::ManagementState`, since that's the single
//! replicated state machine every node must apply identically. This
//! module is the ergonomic client surface over it: issue a command
//! through the local `Raft` handle, translate the result into
//! `ClockError`, and read back the replicated `authorized_tick`.

use consensus::{ManagementCommand, ManagementResponse, ManagementState, TypeConfig};
use openraft::Raft;

#[derive(Debug, thiserror::Error)]
pub enum ClockError {
    /// The command was replicated and applied, but the state machine
    /// rejected it (e.g. acking a tick ahead of the authorized one).
    #[error("{0}")]
    Rejected(String),
    /// The command could not even be committed (not leader, network
    /// failure, etc.) — distinct from an application-level rejection.
    #[error("raft request failed: {0}")]
    Raft(String),
}

async fn issue(raft: &Raft<TypeConfig>, command: ManagementCommand) -> Result<(), ClockError> {
    let outcome = raft
        .client_write::<tokio::sync::oneshot::error::RecvError>(command)
        .await
        .map_err(|e| ClockError::Raft(e.to_string()))?;
    match outcome.data {
        ManagementResponse::Ok => Ok(()),
        ManagementResponse::Rejected { reason } => Err(ClockError::Rejected(reason)),
    }
}

/// Transitions the world from `Uninitialised` to `Running`.
pub async fn start_world(raft: &Raft<TypeConfig>) -> Result<(), ClockError> {
    issue(raft, ManagementCommand::StartWorld).await
}

/// Sets the world's identity. Must be called once, by the bootstrapping
/// node, before `start_world` — every downstream consumer that keys
/// behavior off `ManagementState::world_id` (telemetry emission, replay,
/// checkpoint manifests) treats `None` as "no real world exists yet" and
/// silently no-ops rather than erroring, so skipping this call doesn't
/// fail loudly — it just means those consumers never produce anything.
pub async fn set_world_identity(raft: &Raft<TypeConfig>, world_id: u64) -> Result<(), ClockError> {
    issue(raft, ManagementCommand::SetWorldIdentity { world_id }).await
}

/// Configures which regions must acknowledge a tick before the barrier
/// is satisfied.
pub async fn configure_required_regions(
    raft: &Raft<TypeConfig>,
    regions: Vec<u64>,
) -> Result<(), ClockError> {
    issue(
        raft,
        ManagementCommand::ConfigureRequiredRegions { regions },
    )
    .await
}

/// A region reports completion of `tick`. Only succeeds while
/// `tick == authorized_tick` and the world is `Running` or `Pausing`.
pub async fn ack_tick(
    raft: &Raft<TypeConfig>,
    region_id: u64,
    tick: u64,
) -> Result<(), ClockError> {
    issue(raft, ManagementCommand::AckTick { region_id, tick }).await
}

/// Reads the currently authorized tick from the replicated state.
pub fn authorized_tick(state: &ManagementState) -> u64 {
    state.authorized_tick
}
