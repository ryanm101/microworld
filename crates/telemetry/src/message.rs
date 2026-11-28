//! Telemetry wire types. Deliberately independent of `crates/consensus`'s
//! `ManagementState`/`ManagementCommand` — this crate has no dependency on
//! `consensus` at all (see `lib.rs` doc comment and `Cargo.toml`), so it is
//! structurally incapable of expressing a write/mutation command. A caller
//! that *does* depend on `consensus` (e.g. `region-node`) is responsible for
//! converting its own state into these types before publishing.

use serde::{Deserialize, Serialize};

/// Mirrors `consensus::LifecycleState`'s variants by name, independently
/// defined so this crate never depends on `consensus` itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TelemetryLifecycleState {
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

/// Published to `genesis/{world_id}/world/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldStatus {
    pub world_id: u64,
    pub lifecycle: TelemetryLifecycleState,
}

/// Published to `genesis/{world_id}/world/clock`. Carries the logical tick
/// only — never a wall-clock timestamp (simulation time must never be
/// derived from wall-clock time, per the source spec).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldClock {
    pub world_id: u64,
    pub authorized_tick: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_status_round_trips_through_postcard() {
        let original = WorldStatus {
            world_id: 7,
            lifecycle: TelemetryLifecycleState::Running,
        };
        let bytes = postcard::to_allocvec(&original).unwrap();
        let decoded: WorldStatus = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn world_clock_round_trips_through_postcard() {
        let original = WorldClock {
            world_id: 7,
            authorized_tick: 12_345,
        };
        let bytes = postcard::to_allocvec(&original).unwrap();
        let decoded: WorldClock = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn truncated_bytes_fail_to_decode_rather_than_producing_garbage() {
        let original = WorldClock {
            world_id: 7,
            authorized_tick: 12_345,
        };
        let bytes = postcard::to_allocvec(&original).unwrap();
        let truncated = &bytes[..bytes.len() - 1];
        let result: Result<WorldClock, _> = postcard::from_bytes(truncated);
        assert!(result.is_err());
    }
}
