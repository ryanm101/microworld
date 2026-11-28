use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Cursor;

/// Application-specific write command replicated through Raft. Kept
/// intentionally minimal for A3.3: world identity and a region registry.
/// The real world lifecycle FSM lands in A4.2 — `LifecycleState` here is a
/// placeholder so the state machine shape doesn't need to change later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManagementCommand {
    Noop,
    SetWorldIdentity { world_id: u64 },
    RegisterRegion { region_id: u64, node_id: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManagementResponse {
    Ok,
    Rejected { reason: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LifecycleState {
    #[default]
    Uninitialised,
    Running,
}

/// The replicated application state. `last_applied_log`/`last_membership`
/// are tracked by the storage layer, not duplicated here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManagementState {
    pub world_id: Option<u64>,
    pub regions: BTreeMap<u64, u64>,
    pub lifecycle: LifecycleState,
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
        }
    }
}

openraft::declare_raft_types!(
    pub TypeConfig:
        D = ManagementCommand,
        R = ManagementResponse,
);
