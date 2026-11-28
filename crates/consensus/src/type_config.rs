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
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
                ManagementResponse::Ok
            }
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
                LifecycleState::Pausing => self.lifecycle = LifecycleState::Paused,
                LifecycleState::Running => self.authorized_tick += 1,
                _ => unreachable!("guarded above"),
            }
        }
        ManagementResponse::Ok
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

    #[test]
    fn acking_while_paused_is_rejected() {
        let mut state = running_world_with_regions(&[1]);
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        }); // completes pause -> Paused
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
    fn completing_the_final_tick_while_pausing_freezes_at_that_tick_instead_of_advancing() {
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
            LifecycleState::Paused,
            "barrier satisfied while Pausing must freeze, not advance"
        );
        assert_eq!(
            state.authorized_tick, 0,
            "the authorized tick must stay at the tick that was just completed"
        );
    }

    #[test]
    fn request_resume_from_paused_transitions_to_resuming() {
        let mut state = running_world_with_regions(&[1]);
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        });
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
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        }); // -> Paused, tick stays 0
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
        state.apply(&ManagementCommand::RequestPause);
        state.apply(&ManagementCommand::AckTick {
            region_id: 1,
            tick: 0,
        }); // -> Paused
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
}
