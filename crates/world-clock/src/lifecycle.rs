//! Lifecycle state machine + pause/resume protocol (A4.2). As with
//! `tick`, the real transition rules live in
//! `consensus::type_config::ManagementState` (replicated, single source
//! of truth); this is the client surface over it, covering pause
//! protocol steps 1–6 and 11 from SPEC-infrastructure.md (stop
//! authorizing new ticks, let regions complete the in-flight one,
//! freeze, transition to `Paused`). Steps 7–10 (create/verify/collect
//! regional checkpoints, commit the global manifest) require durable
//! checkpoints, which don't exist until A5 — `Pausing -> Paused` here
//! freezes the tick barrier but does not yet produce a checkpoint.

use consensus::{ManagementCommand, ManagementResponse, TypeConfig};
use openraft::Raft;

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    /// The state machine rejected the transition (e.g. requesting pause
    /// while not Running).
    #[error("{0}")]
    Rejected(String),
    #[error("raft request failed: {0}")]
    Raft(String),
}

async fn issue(raft: &Raft<TypeConfig>, command: ManagementCommand) -> Result<(), LifecycleError> {
    let outcome = raft
        .client_write::<tokio::sync::oneshot::error::RecvError>(command)
        .await
        .map_err(|e| LifecycleError::Raft(e.to_string()))?;
    match outcome.data {
        ManagementResponse::Ok => Ok(()),
        ManagementResponse::Rejected { reason } => Err(LifecycleError::Rejected(reason)),
    }
}

/// `Running` -> `Pausing`. New ticks stop being authorized once the
/// in-flight one completes; see `AckTick`'s freeze-on-barrier behavior.
pub async fn request_pause(raft: &Raft<TypeConfig>) -> Result<(), LifecycleError> {
    issue(raft, ManagementCommand::RequestPause).await
}

/// `Paused` -> `Resuming`. The first of two steps required to resume.
pub async fn request_resume(raft: &Raft<TypeConfig>) -> Result<(), LifecycleError> {
    issue(raft, ManagementCommand::RequestResume).await
}

/// `Resuming` -> `Running`, authorizing the next tick. Rejected unless
/// the world is currently `Resuming` — cannot be used to skip
/// `request_resume` and jump straight from `Paused` to `Running`.
pub async fn commit_resume(raft: &Raft<TypeConfig>) -> Result<(), LifecycleError> {
    issue(raft, ManagementCommand::CommitResume).await
}
