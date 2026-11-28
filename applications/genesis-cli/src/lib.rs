//! Command surface for `genesis-cli`, per SPEC-infrastructure.md §11.5.
//!
//! Scoping note (A5.6): these functions operate against a local
//! `Raft<TypeConfig>` handle, exactly like `world_clock`'s own client
//! modules. A standalone CLI binary that attaches to an *already
//! running, separate* cluster process over the network would need a new
//! admin wire protocol (the Raft RPC path is peer-to-peer between
//! cluster members, not designed for arbitrary external admin clients) —
//! that protocol doesn't exist yet and is not part of any task this
//! crate was scoped against. What's built here is the full, correct,
//! tested command *logic*; wiring a remote transport onto it is future
//! work. `main.rs` drives this logic against an in-process cluster for
//! now, which is honest about what it demonstrates.

pub mod cluster_health;

use consensus::{LifecycleState, ManagementState, TypeConfig};
use openraft::Raft;
use std::time::Duration;
use world_clock::checkpoint::{
    report_checkpoint_complete, status, CheckpointCommandError, StatusReport,
};
use world_clock::lifecycle::{commit_resume, request_pause, request_resume, LifecycleError};
use world_clock::tick::{ack_tick, ClockError};

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("{0}")]
    Lifecycle(#[from] LifecycleError),
    #[error("{0}")]
    Clock(#[from] ClockError),
    #[error("{0}")]
    Checkpoint(#[from] CheckpointCommandError),
    #[error("waited {0:?} but the world never reached the expected state")]
    Timeout(Duration),
    #[error("step is not supported: ticks advance only via each region's own AckTick; no manual tick driver exists yet")]
    StepNotSupported,
}

/// `genesis status`
pub fn status_command(state: &ManagementState) -> StatusReport {
    status(state)
}

/// `genesis cluster-health`. Reads this node's own `Raft::metrics()` —
/// see `cluster_health` module doc for exactly what each `QuorumStatus`
/// means and why a non-leader can't see other nodes' responsiveness.
pub fn cluster_health_command(
    raft: &Raft<TypeConfig>,
    replication_lag_threshold: u64,
) -> cluster_health::ClusterHealthReport {
    let metrics = raft.metrics().borrow().clone();
    cluster_health::cluster_health(&metrics, replication_lag_threshold)
}

/// `genesis pause`. Idempotent: if the world is already `Pausing`,
/// `Checkpointing`, or `Paused`, this is a no-op success rather than
/// surfacing the state machine's "not Running" rejection — repeating
/// the command must never risk a second, duplicate pause cycle.
pub async fn pause_command(
    raft: &Raft<TypeConfig>,
    state: &ManagementState,
) -> Result<(), CommandError> {
    match state.lifecycle {
        LifecycleState::Pausing | LifecycleState::Checkpointing | LifecycleState::Paused => Ok(()),
        _ => request_pause(raft).await.map_err(CommandError::from),
    }
}

/// `genesis resume`. Drives both steps of the resume protocol
/// (`RequestResume` then `CommitResume`) as one operator-facing action.
/// Idempotent: a no-op if already `Running`.
pub async fn resume_command(
    raft: &Raft<TypeConfig>,
    state: &ManagementState,
) -> Result<(), CommandError> {
    if state.lifecycle == LifecycleState::Running {
        return Ok(());
    }
    if state.lifecycle == LifecycleState::Paused {
        request_resume(raft).await?;
    }
    commit_resume(raft).await.map_err(CommandError::from)
}

/// `genesis checkpoint`. Scoping note: a live checkpoint while still
/// `Running` (without pausing) is not implemented — `Checkpointing` only
/// exists as a sub-phase of the pause protocol (A5.3). This command is
/// therefore an explicit alias for `pause`, not a distinct mechanism.
pub async fn checkpoint_command(
    raft: &Raft<TypeConfig>,
    state: &ManagementState,
) -> Result<(), CommandError> {
    pause_command(raft, state).await
}

/// A region reports its checkpoint complete during the `Checkpointing`
/// phase. Exposed separately from `checkpoint_command` because in a
/// real deployment each region calls this for itself, independently of
/// whichever operator issued the original pause.
pub async fn report_checkpoint(
    raft: &Raft<TypeConfig>,
    region_id: u64,
    checkpoint_id: u64,
    checksum: u32,
) -> Result<(), CommandError> {
    report_checkpoint_complete(raft, region_id, checkpoint_id, checksum)
        .await
        .map_err(CommandError::from)
}

/// `genesis step`. Not supported: see `CommandError::StepNotSupported`.
/// Reported explicitly rather than silently no-op'd, so a caller can
/// never mistake "unsupported" for "nothing needed to happen."
pub fn step_command() -> Result<(), CommandError> {
    Err(CommandError::StepNotSupported)
}

/// `genesis restore`. Scoping note: this validates a candidate manifest
/// and regional checkpoint bytes (via `persistence::restore`) — it does
/// not itself re-seed a running cluster's replicated state. In this
/// architecture, a replaced node rejoins the already-running cluster
/// (new incarnation via A5.5's fencing) and catches up through Raft's
/// own log replication, exactly as a healthy learner would; the
/// checkpoint/manifest path is the independently-verifiable backup,
/// used here to confirm that backup is trustworthy before relying on it.
pub fn restore_command(
    manifest: &persistence::GlobalManifest,
    region_checkpoint_bytes: &std::collections::BTreeMap<u64, Vec<u8>>,
) -> Result<Vec<persistence::RestoredRegion>, persistence::RestoreError> {
    persistence::restore(manifest, region_checkpoint_bytes)
}

/// Re-exported for callers that need to drive a region's own tick
/// acknowledgement as part of a demo/test harness (not part of the
/// operator-facing command surface above, but genuinely part of "the
/// commands this crate wraps").
pub async fn ack_tick_command(
    raft: &Raft<TypeConfig>,
    region_id: u64,
    tick: u64,
) -> Result<(), CommandError> {
    ack_tick(raft, region_id, tick)
        .await
        .map_err(CommandError::from)
}
