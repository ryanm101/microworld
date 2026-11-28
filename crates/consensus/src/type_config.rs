use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

/// Application-specific write command replicated through Raft. World
/// identity/region registry landed in A3.3; tick authorization and
/// lifecycle transitions (A4.1/A4.2) extend the same state machine rather
/// than living in a separate one, since this is the single source of
/// truth every node must apply identically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManagementCommand {
    Noop,
    SetWorldIdentity {
        world_id: u64,
    },
    RegisterRegion {
        region_id: u64,
        node_id: u64,
    },
    /// Configures which regions must acknowledge a tick before the
    /// barrier is satisfied. A world-configuration command, not something
    /// a region issues for itself.
    ConfigureRequiredRegions {
        regions: Vec<u64>,
    },
    /// Transitions `Uninitialised` -> `Running`. `Initialising` is a
    /// reserved-but-unexercised intermediate state (see `LifecycleState`);
    /// nothing in A4 yet needs to pause mid-initialisation.
    StartWorld,
    /// A region reports that it has completed `tick`. Only valid while
    /// `tick == authorized_tick` and the world is `Running` or `Pausing`.
    AckTick {
        region_id: u64,
        tick: u64,
    },
    /// `Running` -> `Pausing`: stop authorizing new ticks once the
    /// in-flight one completes.
    RequestPause,
    /// `Paused` -> `Resuming`: the first of two steps required to resume
    /// (see `CommitResume`) — deliberately not a single direct
    /// `Paused` -> `Running` transition, so a caller can't skip the
    /// readiness checks a real resume will eventually gate on (A5.4).
    RequestResume,
    /// `Resuming` -> `Running`, and authorizes the next tick. Rejected if
    /// the world isn't currently `Resuming` — in particular, this cannot
    /// be used to jump straight from `Paused` to `Running`.
    CommitResume,
    /// A region reports that it has durably persisted its checkpoint for
    /// the tick the world just froze at. Only valid while `Checkpointing`;
    /// once every required region has reported, the world transitions to
    /// `Paused`. A Raft majority committing this command is not the same
    /// as every region's checkpoint existing — see `ManagementState::
    /// checkpoint_acks` and the manifest built from it.
    ReportCheckpointComplete {
        region_id: u64,
        checkpoint_id: u64,
        checksum: u32,
    },
    /// Assigns a new incarnation to `node_id` — issued when hardware for
    /// that node is replaced. Must be strictly greater than any
    /// previously assigned incarnation for the same node, which is what
    /// makes the old board's credentials permanently stale.
    AssignIncarnation {
        node_id: u64,
        incarnation: u64,
    },
    /// A node presents its incarnation (e.g. on rejoin after a restart).
    /// Rejected if it doesn't match the most recently assigned
    /// incarnation for that node — this is the fencing check that keeps
    /// a replaced board from rejoining with stale credentials.
    PresentIncarnation {
        node_id: u64,
        incarnation: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManagementResponse {
    Ok,
    Rejected { reason: String },
}

/// Mirrors the full lifecycle enumerated in SPEC-infrastructure.md so the
/// state machine's shape doesn't need to change when later phases need
/// the remaining states. Only `Uninitialised`/`Running`/`Pausing`/
/// `Paused`/`Resuming` have real transition logic in A4; the rest
/// (`Initialising`, `Checkpointing`, `Maintenance`, `Recovering`,
/// `Degraded`, `Failed`, `Shutdown`) are reserved for A5+ and are not
/// reachable yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LifecycleState {
    #[default]
    Uninitialised,
    Initialising,
    Running,
    Pausing,
    Checkpointing,
    Paused,
    Resuming,
    Maintenance,
    Recovering,
    Degraded,
    Failed,
    Shutdown,
}

/// The replicated application state. `last_applied_log`/`last_membership`
/// are tracked by the storage layer, not duplicated here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ManagementState {
    pub world_id: Option<u64>,
    pub regions: BTreeMap<u64, u64>,
    pub lifecycle: LifecycleState,
    /// The tick every required region must acknowledge before the next
    /// tick is authorized. Starts at 0 (the first tick to be worked on).
    pub authorized_tick: u64,
    pub required_regions: BTreeSet<u64>,
    /// Regions that have acknowledged `authorized_tick`, for the barrier
    /// currently in progress. Cleared whenever the barrier is satisfied.
    pub pending_tick_acks: BTreeSet<u64>,
    /// `region_id -> (checkpoint_id, checksum)` for regions that have
    /// reported completion during the current `Checkpointing` phase.
    /// Cleared at the start of every new pause cycle (`RequestPause`),
    /// not merely once satisfied, so a stale ack from a previous cycle
    /// can never be mistaken for progress on this one.
    pub checkpoint_acks: BTreeMap<u64, (u64, u32)>,
    /// The tick the world was frozen at by the most recently *completed*
    /// checkpoint cycle (set when `Checkpointing` -> `Paused`). Distinct
    /// from `authorized_tick`, which keeps meaning "the tick currently
    /// being worked on."
    pub last_checkpointed_tick: Option<u64>,
    /// `node_id -> most recently assigned incarnation`. A node may only
    /// act under an incarnation that matches this map; anything older
    /// is fenced out by `PresentIncarnation`.
    pub incarnations: BTreeMap<u64, u64>,
}

fn rejected(reason: impl Into<String>) -> ManagementResponse {
    ManagementResponse::Rejected {
        reason: reason.into(),
    }
}

impl ManagementState {
    pub fn apply(&mut self, command: &ManagementCommand) -> ManagementResponse {
        match command {
            ManagementCommand::Noop => ManagementResponse::Ok,
            ManagementCommand::SetWorldIdentity { world_id } => {
                self.world_id = Some(*world_id);
                ManagementResponse::Ok
            }
            ManagementCommand::RegisterRegion { region_id, node_id } => {
                if let Some(existing) = self.regions.get(region_id) {
                    if existing != node_id {
                        return ManagementResponse::Rejected {
                            reason: format!(
                                "region {region_id} is already owned by node {existing}, cannot reassign to {node_id}"
                            ),
                        };
                    }
                }
                self.regions.insert(*region_id, *node_id);
                ManagementResponse::Ok
            }
            ManagementCommand::ConfigureRequiredRegions { regions } => {
                self.required_regions = regions.iter().copied().collect();
                ManagementResponse::Ok
            }
            ManagementCommand::StartWorld => {
                if self.lifecycle != LifecycleState::Uninitialised {
                    return rejected(format!(
                        "cannot start the world from {:?}, only from Uninitialised",
                        self.lifecycle
                    ));
                }
                self.lifecycle = LifecycleState::Running;
                ManagementResponse::Ok
            }
            ManagementCommand::AckTick { region_id, tick } => {
                self.apply_ack_tick(*region_id, *tick)
            }
            ManagementCommand::RequestPause => {
                if self.lifecycle != LifecycleState::Running {
                    return rejected(format!(
                        "cannot request pause from {:?}, only from Running",
                        self.lifecycle
                    ));
                }
                self.lifecycle = LifecycleState::Pausing;
                self.checkpoint_acks.clear();
                ManagementResponse::Ok
            }
            ManagementCommand::ReportCheckpointComplete {
                region_id,
                checkpoint_id,
                checksum,
            } => self.apply_report_checkpoint_complete(*region_id, *checkpoint_id, *checksum),
            ManagementCommand::AssignIncarnation {
                node_id,
                incarnation,
            } => self.apply_assign_incarnation(*node_id, *incarnation),
            ManagementCommand::PresentIncarnation {
                node_id,
                incarnation,
            } => self.apply_present_incarnation(*node_id, *incarnation),
            ManagementCommand::RequestResume => {
                if self.lifecycle != LifecycleState::Paused {
                    return rejected(format!(
                        "cannot request resume from {:?}, only from Paused",
                        self.lifecycle
                    ));
                }
                self.lifecycle = LifecycleState::Resuming;
                ManagementResponse::Ok
            }
            ManagementCommand::CommitResume => {
                if self.lifecycle != LifecycleState::Resuming {
                    return rejected(format!(
                        "cannot commit resume from {:?}, only from Resuming (call RequestResume first)",
                        self.lifecycle
                    ));
                }
                self.lifecycle = LifecycleState::Running;
                self.authorized_tick += 1;
                self.pending_tick_acks.clear();
                ManagementResponse::Ok
            }
        }
    }

    fn apply_ack_tick(&mut self, region_id: u64, tick: u64) -> ManagementResponse {
        match self.lifecycle {
            LifecycleState::Running | LifecycleState::Pausing => {}
            other => {
                return rejected(format!(
                    "tick acknowledgement rejected: world is {other:?}, not Running or Pausing"
                ))
            }
        }
        if !self.required_regions.contains(&region_id) {
            return rejected(format!(
                "region {region_id} is not in the configured required-regions set"
            ));
        }
        if tick != self.authorized_tick {
            return rejected(format!(
                "ack for tick {tick} does not match the currently authorized tick {}",
                self.authorized_tick
            ));
        }
        self.pending_tick_acks.insert(region_id);
        if self.pending_tick_acks.is_superset(&self.required_regions) {
            self.pending_tick_acks.clear();
            match self.lifecycle {
                // The tick barrier is satisfied, but the world is not
                // safe to power off until every region's checkpoint is
                // also durably reported — see `apply_report_checkpoint_complete`.
                LifecycleState::Pausing => self.lifecycle = LifecycleState::Checkpointing,
                LifecycleState::Running => self.authorized_tick += 1,
                _ => unreachable!("guarded above"),
            }
        }
        ManagementResponse::Ok
    }

    fn apply_report_checkpoint_complete(
        &mut self,
        region_id: u64,
        checkpoint_id: u64,
        checksum: u32,
    ) -> ManagementResponse {
        if self.lifecycle != LifecycleState::Checkpointing {
            return rejected(format!(
                "checkpoint report rejected: world is {:?}, not Checkpointing",
                self.lifecycle
            ));
        }
        if !self.required_regions.contains(&region_id) {
            return rejected(format!(
                "region {region_id} is not in the configured required-regions set"
            ));
        }
        self.checkpoint_acks
            .insert(region_id, (checkpoint_id, checksum));
        if self
            .checkpoint_acks
            .keys()
            .copied()
            .collect::<BTreeSet<_>>()
            .is_superset(&self.required_regions)
        {
            self.lifecycle = LifecycleState::Paused;
            self.last_checkpointed_tick = Some(self.authorized_tick);
        }
        ManagementResponse::Ok
    }

    fn apply_assign_incarnation(&mut self, node_id: u64, incarnation: u64) -> ManagementResponse {
        if let Some(&current) = self.incarnations.get(&node_id) {
            if incarnation <= current {
                return rejected(format!(
                    "incarnation {incarnation} for node {node_id} is not strictly greater \
                     than the current incarnation {current}"
                ));
            }
        }
        self.incarnations.insert(node_id, incarnation);
        ManagementResponse::Ok
    }

    fn apply_present_incarnation(&self, node_id: u64, incarnation: u64) -> ManagementResponse {
        match self.incarnations.get(&node_id) {
            Some(&current) if current == incarnation => ManagementResponse::Ok,
            Some(&current) => rejected(format!(
                "node {node_id} presented stale incarnation {incarnation}; \
                 the current valid incarnation is {current}"
            )),
            None => rejected(format!("node {node_id} has no assigned incarnation yet")),
        }
    }
}

openraft::declare_raft_types!(
    pub TypeConfig:
        D = ManagementCommand,
        R = ManagementResponse,
);

#[cfg(test)]
mod tick_and_lifecycle_tests {
    use super::*;

    fn running_world_with_regions(regions: &[u64]) -> ManagementState {
        let mut state = ManagementState::default();
        assert_eq!(
            state.apply(&ManagementCommand::StartWorld),
            ManagementResponse::Ok
        );
        assert_eq!(
            state.apply(&ManagementCommand::ConfigureRequiredRegions {
                regions: regions.to_vec()
            }),
            ManagementResponse::Ok
        );
        state
    }

    #[test]
    fn starting_the_world_transitions_from_uninitialised_to_running() {
        let mut state = ManagementState::default();
        assert_eq!(state.lifecycle, LifecycleState::Uninitialised);
        assert_eq!(
            state.apply(&ManagementCommand::StartWorld),
            ManagementResponse::Ok
        );
        assert_eq!(state.lifecycle, LifecycleState::Running);
    }

    #[test]
    fn starting_the_world_twice_is_rejected() {
        let mut state = ManagementState::default();
        state.apply(&ManagementCommand::StartWorld);
        let response = state.apply(&ManagementCommand::StartWorld);
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
        assert_eq!(
            state.lifecycle,
            LifecycleState::Running,
            "a rejected second start must not change the existing state"
        );
    }

    #[test]
    fn acking_the_authorized_tick_from_all_required_regions_advances_the_tick() {
        let mut state = running_world_with_regions(&[1, 2]);
        assert_eq!(state.authorized_tick, 0);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
        assert_eq!(state.authorized_tick, 0, "barrier not yet satisfied");
        state.apply(&ManagementCommand::AckTick {
            region_id: 2,
            tick: 0,
        });
        assert_eq!(state.authorized_tick, 1, "barrier satisfied, tick advances");
        assert!(
            state.pending_tick_acks.is_empty(),
            "acks must reset for the new tick"
        );
    }

    #[test]
    fn a_partial_set_of_acks_does_not_advance_the_tick() {
        let mut state = running_world_with_regions(&[1, 2, 3]);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
        state.apply(&ManagementCommand::AckTick {
            region_id: 2,
            tick: 0,
        });
        assert_eq!(
            state.authorized_tick, 0,
            "two of three required regions is not enough to satisfy the barrier"
        );
    }

    #[test]
    fn acking_a_tick_other_than_the_currently_authorized_one_is_rejected_and_does_not_advance() {
        let mut state = running_world_with_regions(&[1]);
        let response = state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 1,
        });
        assert!(
            matches!(response, ManagementResponse::Rejected { .. }),
            "a region must not be able to ack a tick ahead of the currently authorized one"
        );
        assert_eq!(state.authorized_tick, 0);
        assert!(state.pending_tick_acks.is_empty());
    }

    #[test]
    fn acking_from_an_unconfigured_region_is_rejected() {
        let mut state = running_world_with_regions(&[1, 2]);
        let response = state.apply(&ManagementCommand::AckTick {
            region_id: 99,
            tick: 0,
        });
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
        assert!(state.pending_tick_acks.is_empty());
    }

    /// Drives a world from `Running` all the way to `Paused`: request
    /// pause, satisfy the tick barrier, then report every required
    /// region's checkpoint as complete.
    fn pause_and_complete_checkpoint(state: &mut ManagementState, regions: &[u64]) {
        state.apply(&ManagementCommand::RequestPause);
        let tick = state.authorized_tick;
        for &region_id in regions {
            state.apply(&ManagementCommand::AckTick { region_id, tick });
        }
        assert_eq!(
            state.lifecycle,
            LifecycleState::Checkpointing,
            "tick barrier satisfied while Pausing must land in Checkpointing, not Paused"
        );
        for (index, &region_id) in regions.iter().enumerate() {
            state.apply(&ManagementCommand::ReportCheckpointComplete {
                region_id,
                checkpoint_id: 1000 + index as u64,
                checksum: 0xDEAD_0000 + index as u32,
            });
        }
    }

    #[test]
    fn acking_while_paused_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        pause_and_complete_checkpoint(&mut state, &[1]);
        assert_eq!(state.lifecycle, LifecycleState::Paused);
        let response = state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
        assert!(
            matches!(response, ManagementResponse::Rejected { .. }),
            "no tick-advancing operation may succeed while Paused"
        );
    }

    #[test]
    fn tick_barrier_satisfied_while_pausing_lands_in_checkpointing_not_paused() {
        let mut state = running_world_with_regions(&[1, 2]);
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
        assert_eq!(
            state.lifecycle,
            LifecycleState::Pausing,
            "barrier not yet satisfied"
        );
        state.apply(&ManagementCommand::AckTick {
            region_id: 2,
            tick: 0,
        });
        assert_eq!(
            state.lifecycle,
            LifecycleState::Checkpointing,
            "the tick barrier alone must never be reported as a complete pause — \
             checkpoints still need to be durably confirmed by every region"
        );
        assert_eq!(
            state.authorized_tick, 0,
            "the authorized tick must stay at the tick that was just completed"
        );
    }

    #[test]
    fn a_partial_set_of_checkpoint_reports_never_transitions_to_paused() {
        let mut state = running_world_with_regions(&[1, 2, 3]);
        state.apply(&ManagementCommand::RequestPause);
        for region_id in [1, 2, 3] {
            state.apply(&ManagementCommand::AckTick { region_id, tick: 0 });
        }
        assert_eq!(state.lifecycle, LifecycleState::Checkpointing);
        state.apply(&ManagementCommand::ReportCheckpointComplete {
            region_id: 1,
            checkpoint_id: 1,
            checksum: 1,
        });
        state.apply(&ManagementCommand::ReportCheckpointComplete {
            region_id: 2,
            checkpoint_id: 2,
            checksum: 2,
        });
        assert_eq!(
            state.lifecycle,
            LifecycleState::Checkpointing,
            "two of three required regions' checkpoints is not enough — this must never \
             be reported as Paused / safe to power off"
        );
    }

    #[test]
    fn reporting_a_checkpoint_outside_checkpointing_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        let response = state.apply(&ManagementCommand::ReportCheckpointComplete {
            region_id: 1,
            checkpoint_id: 1,
            checksum: 1,
        });
        assert!(
            matches!(response, ManagementResponse::Rejected { .. }),
            "a checkpoint report while Running (not Checkpointing) must be rejected"
        );
    }

    #[test]
    fn reporting_a_checkpoint_from_an_unconfigured_region_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
        assert_eq!(state.lifecycle, LifecycleState::Checkpointing);
        let response = state.apply(&ManagementCommand::ReportCheckpointComplete {
            region_id: 99,
            checkpoint_id: 1,
            checksum: 1,
        });
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
        assert!(!state.checkpoint_acks.contains_key(&99));
    }

    #[test]
    fn checkpoint_acks_do_not_carry_over_between_pause_cycles() {
        let mut state = running_world_with_regions(&[1, 2]);
        // First cycle: only region 1 reports before we resume (simulating
        // an operator who requests resume without waiting — RequestResume
        // is rejected while Checkpointing, so we go around via Paused).
        pause_and_complete_checkpoint(&mut state, &[1, 2]);
        assert!(state.checkpoint_acks.contains_key(&1));
        state.apply(&ManagementCommand::RequestResume);
        state.apply(&ManagementCommand::CommitResume);
        assert_eq!(state.lifecycle, LifecycleState::Running);

        // Second cycle begins: stale acks from cycle one must be gone
        // the moment RequestPause is issued, not merely once satisfied.
        state.apply(&ManagementCommand::RequestPause);
        assert!(
            state.checkpoint_acks.is_empty(),
            "a new pause cycle must not start with leftover acks from the previous cycle"
        );
    }

    #[test]
    fn request_pause_from_running_transitions_to_pausing() {
        let mut state = running_world_with_regions(&[1]);
        assert_eq!(
            state.apply(&ManagementCommand::RequestPause),
            ManagementResponse::Ok
        );
        assert_eq!(state.lifecycle, LifecycleState::Pausing);
    }

    #[test]
    fn request_pause_when_not_running_is_rejected() {
        let mut state = ManagementState::default(); // Uninitialised
        let response = state.apply(&ManagementCommand::RequestPause);
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
    }

    #[test]
    fn request_resume_from_paused_transitions_to_resuming() {
        let mut state = running_world_with_regions(&[1]);
        pause_and_complete_checkpoint(&mut state, &[1]);
        assert_eq!(state.lifecycle, LifecycleState::Paused);
        assert_eq!(
            state.apply(&ManagementCommand::RequestResume),
            ManagementResponse::Ok
        );
        assert_eq!(state.lifecycle, LifecycleState::Resuming);
    }

    #[test]
    fn request_resume_when_not_paused_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        let response = state.apply(&ManagementCommand::RequestResume);
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
    }

    #[test]
    fn commit_resume_from_resuming_transitions_to_running_and_authorizes_the_next_tick() {
        let mut state = running_world_with_regions(&[1]);
        pause_and_complete_checkpoint(&mut state, &[1]); // -> Paused, tick stays 0
        state.apply(&ManagementCommand::RequestResume); // -> Resuming
        let response = state.apply(&ManagementCommand::CommitResume);
        assert_eq!(response, ManagementResponse::Ok);
        assert_eq!(state.lifecycle, LifecycleState::Running);
        assert_eq!(
            state.authorized_tick, 1,
            "resuming must authorize the next tick after the one the world froze at"
        );
    }

    #[test]
    fn commit_resume_directly_from_paused_without_request_resume_first_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        pause_and_complete_checkpoint(&mut state, &[1]); // -> Paused
        assert_eq!(state.lifecycle, LifecycleState::Paused);
        let response = state.apply(&ManagementCommand::CommitResume);
        assert!(
            matches!(response, ManagementResponse::Rejected { .. }),
            "CommitResume must require RequestResume first; Paused -> Running directly must not be possible"
        );
        assert_eq!(
            state.lifecycle,
            LifecycleState::Paused,
            "a rejected CommitResume must not change the lifecycle"
        );
    }

    #[test]
    fn assigning_a_first_incarnation_to_a_node_succeeds() {
        let mut state = ManagementState::default();
        let response = state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 1,
        });
        assert_eq!(response, ManagementResponse::Ok);
        assert_eq!(state.incarnations.get(&1), Some(&1));
    }

    #[test]
    fn assigning_a_strictly_greater_incarnation_replaces_the_previous_one() {
        let mut state = ManagementState::default();
        state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 1,
        });
        let response = state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 2,
        });
        assert_eq!(response, ManagementResponse::Ok);
        assert_eq!(state.incarnations.get(&1), Some(&2));
    }

    #[test]
    fn assigning_an_incarnation_that_is_not_strictly_greater_is_rejected() {
        let mut state = ManagementState::default();
        state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 5,
        });
        let same = state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 5,
        });
        let lower = state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 3,
        });
        assert!(matches!(same, ManagementResponse::Rejected { .. }));
        assert!(matches!(lower, ManagementResponse::Rejected { .. }));
        assert_eq!(
            state.incarnations.get(&1),
            Some(&5),
            "a rejected (re)assignment must not change the recorded incarnation"
        );
    }

    #[test]
    fn presenting_the_current_valid_incarnation_succeeds() {
        let mut state = ManagementState::default();
        state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 7,
        });
        let response = state.apply(&ManagementCommand::PresentIncarnation {
            node_id: 1,
            incarnation: 7,
        });
        assert_eq!(response, ManagementResponse::Ok);
    }

    #[test]
    fn a_node_presenting_a_stale_incarnation_after_hardware_replacement_is_rejected() {
        let mut state = ManagementState::default();
        state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 1,
        });
        // Hardware for node 1 is replaced; the cluster assigns a new
        // incarnation.
        state.apply(&ManagementCommand::AssignIncarnation {
            node_id: 1,
            incarnation: 2,
        });
        // The old board attempts to rejoin with its stale credentials.
        let response = state.apply(&ManagementCommand::PresentIncarnation {
            node_id: 1,
            incarnation: 1,
        });
        assert!(
            matches!(response, ManagementResponse::Rejected { .. }),
            "a node presenting an invalidated incarnation must be rejected by the cluster"
        );
    }

    #[test]
    fn presenting_an_incarnation_for_a_node_with_no_assignment_yet_is_rejected_not_a_panic() {
        let state = ManagementState::default();
        let response = state.apply_present_incarnation(42, 1);
        assert!(matches!(response, ManagementResponse::Rejected { .. }));
    }
}
