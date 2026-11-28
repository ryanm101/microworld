//! Checkpoint/pause status reporting and the checkpoint-completion
//! client call (A5.3's `ReportCheckpointComplete`), following the same
//! pattern as `tick`/`lifecycle`: the real rules live in
//! `consensus::type_config::ManagementState`, this is the ergonomic
//! client surface over it.

use consensus::{
    LifecycleState, ManagementCommand, ManagementResponse, ManagementState, TypeConfig,
};
use openraft::Raft;
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error)]
pub enum CheckpointCommandError {
    #[error("{0}")]
    Rejected(String),
    #[error("raft request failed: {0}")]
    Raft(String),
}

async fn issue(
    raft: &Raft<TypeConfig>,
    command: ManagementCommand,
) -> Result<(), CheckpointCommandError> {
    let outcome = raft
        .client_write::<tokio::sync::oneshot::error::RecvError>(command)
        .await
        .map_err(|e| CheckpointCommandError::Raft(e.to_string()))?;
    match outcome.data {
        ManagementResponse::Ok => Ok(()),
        ManagementResponse::Rejected { reason } => Err(CheckpointCommandError::Rejected(reason)),
    }
}

/// A region reports that it has durably persisted its checkpoint for the
/// tick the world just froze at.
pub async fn report_checkpoint_complete(
    raft: &Raft<TypeConfig>,
    region_id: u64,
    checkpoint_id: u64,
    checksum: u32,
) -> Result<(), CheckpointCommandError> {
    issue(
        raft,
        ManagementCommand::ReportCheckpointComplete {
            region_id,
            checkpoint_id,
            checksum,
        },
    )
    .await
}

/// A read-only, operator-facing view of pause/checkpoint progress.
/// Deliberately conservative: `safe_to_power_off` is only ever `true`
/// once every required region has actually reported a checkpoint —
/// never inferred from the tick barrier alone (see
/// `ManagementState::apply_report_checkpoint_complete`, which is the
/// only place that sets `Paused`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusReport {
    pub lifecycle: LifecycleState,
    pub authorized_tick: u64,
    pub last_checkpointed_tick: Option<u64>,
    pub missing_checkpoint_regions: BTreeSet<u64>,
}

impl StatusReport {
    pub fn safe_to_power_off(&self) -> bool {
        self.lifecycle == LifecycleState::Paused && self.missing_checkpoint_regions.is_empty()
    }
}

pub fn status(state: &ManagementState) -> StatusReport {
    let missing_checkpoint_regions = if state.lifecycle == LifecycleState::Checkpointing {
        state
            .required_regions
            .iter()
            .copied()
            .filter(|region| !state.checkpoint_acks.contains_key(region))
            .collect()
    } else {
        BTreeSet::new()
    };
    StatusReport {
        lifecycle: state.lifecycle,
        authorized_tick: state.authorized_tick,
        last_checkpointed_tick: state.last_checkpointed_tick,
        missing_checkpoint_regions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use consensus::ManagementState;

    fn state_with(lifecycle: LifecycleState, required: &[u64], acked: &[u64]) -> ManagementState {
        let mut state = ManagementState {
            lifecycle,
            required_regions: required.iter().copied().collect(),
            ..Default::default()
        };
        for &region in acked {
            state
                .checkpoint_acks
                .insert(region, (region, region as u32));
        }
        state
    }

    #[test]
    fn status_reports_safe_to_power_off_only_once_paused_with_no_missing_regions() {
        let mut state = state_with(LifecycleState::Paused, &[1, 2], &[1, 2]);
        state.last_checkpointed_tick = Some(5);
        let report = status(&state);
        assert!(report.safe_to_power_off());
        assert_eq!(report.last_checkpointed_tick, Some(5));
    }

    #[test]
    fn status_never_reports_safe_to_power_off_while_checkpointing_even_with_one_region_missing() {
        let state = state_with(LifecycleState::Checkpointing, &[1, 2, 3], &[1, 2]);
        let report = status(&state);
        assert!(
            !report.safe_to_power_off(),
            "region 3 hasn't reported — this must never be reported as safe to power off"
        );
        assert_eq!(report.missing_checkpoint_regions, [3].into_iter().collect());
    }

    #[test]
    fn status_while_running_reports_no_missing_regions_since_no_checkpoint_is_in_progress() {
        let state = state_with(LifecycleState::Running, &[1, 2], &[]);
        let report = status(&state);
        assert!(report.missing_checkpoint_regions.is_empty());
        assert!(!report.safe_to_power_off());
    }
}
