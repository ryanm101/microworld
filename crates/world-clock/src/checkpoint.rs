//! Checkpoint/pause status reporting and the checkpoint-completion
//! client call (A5.3's `ReportCheckpointComplete`), following the same
//! pattern as `tick`/`lifecycle`: the real rules live in
//! `consensus::type_config::ManagementState`, this is the ergonomic
//! client surface over it.

use consensus::{
    LifecycleState, ManagementCommand, ManagementResponse, ManagementState, TypeConfig,
};
use openraft::Raft;
use persistence::GlobalManifest;
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error)]
pub enum CheckpointCommandError {
    #[error("{0}")]
    Rejected(String),
    #[error("raft request failed: {0}")]
    Raft(String),
}

/// The outcome of checking a node's local checkpoint file against a
/// global manifest at startup — real Success Criterion 8 ("nodes verify
/// tick against the manifest on restart"), not just an isolated,
/// never-called library function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupCheckpointVerification {
    /// No local checkpoint file exists. A genuinely fresh/blank node —
    /// legitimate, not an error.
    Fresh,
    /// A local checkpoint exists and matches the manifest at this tick.
    Verified { tick: u64 },
    /// A local checkpoint exists but no manifest was available to check
    /// it against. Proceeding is still allowed (the manifest may simply
    /// not be co-located with this node), but the caller should treat
    /// this as weaker than `Verified` — e.g. log it distinctly.
    Unverifiable,
}

/// Verifies a region's local checkpoint bytes against a global manifest
/// before the node is allowed to consider itself caught up. Returns an
/// error — which callers (e.g. `region-node`'s startup path) must treat
/// as fatal, not a warning — only when a checkpoint positively
/// disagrees with the manifest (tick mismatch, wrong checkpoint
/// entirely, or corrupt bytes). A missing checkpoint or missing
/// manifest are both legitimate non-error cases; see
/// `StartupCheckpointVerification`.
pub fn verify_local_checkpoint_on_startup(
    region_id: u64,
    checkpoint_bytes: Option<&[u8]>,
    manifest: Option<&GlobalManifest>,
) -> Result<StartupCheckpointVerification, CheckpointCommandError> {
    let Some(bytes) = checkpoint_bytes else {
        return Ok(StartupCheckpointVerification::Fresh);
    };
    let Some(manifest) = manifest else {
        return Ok(StartupCheckpointVerification::Unverifiable);
    };
    let checkpoint_ref = manifest.region_checkpoints.get(&region_id).ok_or_else(|| {
        CheckpointCommandError::Rejected(format!(
            "a local checkpoint exists for region {region_id}, but the manifest records no \
             checkpoint for it at all — refusing to guess which tick it belongs to"
        ))
    })?;
    let checkpoint =
        persistence::verify_region_checkpoint(region_id, bytes, checkpoint_ref, manifest)
            .map_err(|e| CheckpointCommandError::Rejected(e.to_string()))?;
    Ok(StartupCheckpointVerification::Verified {
        tick: checkpoint.captured_tick,
    })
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

    // verify_local_checkpoint_on_startup: real Success Criterion 8.

    use persistence::{Checkpoint, RegionCheckpointRef};

    fn checkpoint_for(region_id: u64, tick: u64) -> Checkpoint {
        Checkpoint::new(
            identifiers::CheckpointId::new(region_id),
            identifiers::WorldId::new(1),
            tick,
            vec![1, 2, 3],
        )
    }

    fn manifest_recording(region_id: u64, tick: u64, checkpoint: &Checkpoint) -> GlobalManifest {
        let mut manifest = GlobalManifest::new(
            identifiers::WorldId::new(1),
            tick,
            [region_id].into_iter().collect(),
        );
        manifest.record(
            region_id,
            RegionCheckpointRef {
                checkpoint_id: checkpoint.checkpoint_id,
                checksum: persistence::content_checksum(&checkpoint.to_bytes()),
            },
        );
        manifest
    }

    #[test]
    fn a_node_with_no_local_checkpoint_file_is_reported_fresh_not_an_error() {
        let result = verify_local_checkpoint_on_startup(1, None, None).unwrap();
        assert_eq!(result, StartupCheckpointVerification::Fresh);
    }

    #[test]
    fn a_matching_local_checkpoint_verifies_against_the_manifest() {
        let checkpoint = checkpoint_for(3, 7);
        let bytes = checkpoint.to_bytes();
        let manifest = manifest_recording(3, 7, &checkpoint);

        let result = verify_local_checkpoint_on_startup(3, Some(&bytes), Some(&manifest)).unwrap();
        assert_eq!(result, StartupCheckpointVerification::Verified { tick: 7 });
    }

    #[test]
    fn a_local_checkpoint_with_no_manifest_available_is_unverifiable_but_not_an_error() {
        let checkpoint = checkpoint_for(3, 7);
        let bytes = checkpoint.to_bytes();

        let result = verify_local_checkpoint_on_startup(3, Some(&bytes), None).unwrap();
        assert_eq!(result, StartupCheckpointVerification::Unverifiable);
    }

    #[test]
    fn a_local_checkpoint_whose_tick_disagrees_with_the_manifest_is_rejected_loudly() {
        // The node loaded a checkpoint for tick 6, but the manifest
        // this node is restarting alongside says the world is at tick
        // 7 — this must never be silently accepted as "caught up".
        let stale_checkpoint = checkpoint_for(3, 6);
        let stale_bytes = stale_checkpoint.to_bytes();
        let current_checkpoint = checkpoint_for(3, 7);
        let manifest = manifest_recording(3, 7, &current_checkpoint);

        let result = verify_local_checkpoint_on_startup(3, Some(&stale_bytes), Some(&manifest));
        assert!(
            result.is_err(),
            "a tick mismatch between the local checkpoint and the manifest must be a hard error, \
             not something that lets the node proceed as if it were caught up"
        );
    }

    #[test]
    fn a_local_checkpoint_for_a_region_the_manifest_never_recorded_is_rejected() {
        let checkpoint = checkpoint_for(3, 7);
        let bytes = checkpoint.to_bytes();
        // Manifest only knows about region 4, not region 3.
        let manifest = manifest_recording(4, 7, &checkpoint_for(4, 7));

        let result = verify_local_checkpoint_on_startup(3, Some(&bytes), Some(&manifest));
        assert!(result.is_err());
    }
}
