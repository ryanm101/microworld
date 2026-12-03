//! Primitive motor actions and world-side legality enforcement.
//!
//! A brain (or, for now, a test) can *propose* any [`ActionIntent`] it
//! likes. Whether that action is physically possible is decided here,
//! by the world, from world state — never by trusting whatever proposed
//! the action. There is deliberately no `HUNT`/`BUILD`/`TRADE`-style
//! high-level action: only primitives that the world can evaluate
//! directly against geography and the actor's own aliveness.

use geography::{RegionMap, TerrainType, REGION_SIZE};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Direction {
    North,
    South,
    East,
    West,
}

impl Direction {
    /// The `(dx, dy)` step this direction moves one tile. `pub` (not
    /// just used internally by [`evaluate_action_with`]'s `Move`
    /// handling) because `simulation-core`'s real `Strike(Direction)`
    /// dispatch needs the exact same tile-offset rule to find the
    /// target tile a strike points at — see `ActionKind::Strike`'s doc
    /// comment ("a tick loop decides whether a target exists"), which
    /// requires this computation outside `motor` itself.
    pub fn delta(self) -> (i64, i64) {
        match self {
            Direction::North => (0, -1),
            Direction::South => (0, 1),
            Direction::East => (1, 0),
            Direction::West => (-1, 0),
        }
    }
}

/// The primitive action set (SPEC-survival-learning.md §20). `Grasp`/
/// `Release`/`Ingest` carry no payload yet — they'll gain inventory/
/// resource targets once the `motor` crate is wired into a tick loop
/// with real inventories and ecology, which is beyond B2's scope.
///
/// `Vocalise` carries a raw repertoire index (`u8`), not a
/// `communication::SignalId` — `motor` has no dependency on
/// `communication` (that crate depends on `motor`, not the other way
/// around), so the index is interpreted by whatever repertoire the
/// caller is using. `motor` only knows "produce sound #N," never what,
/// if anything, that sound means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ActionKind {
    Move(Direction),
    /// Change orientation without changing position. Real and
    /// brain-selectable since this action set was first defined, and
    /// already always legal (see [`evaluate_action_with`]'s handling,
    /// which returns the actor's current position unchanged) — but
    /// `motor` itself has no "orientation" state to write into (this
    /// crate carries no per-actor state at all, only the legality
    /// rule), so a caller with real per-actor state is who actually
    /// records the resulting facing. `simulation_core::SimIndividual::
    /// facing` is that real consequence: `advance_individual_one_tick`
    /// sets it directly from this variant's payload, and
    /// `ecology::ForagingGrid::nearest_within_facing_bias` is the one
    /// real behavioral effect that orientation then has (see that
    /// method's own doc comment).
    Rotate(Direction),
    Grasp,
    Release,
    Ingest,
    Vocalise(u8),
    Rest,
    NoOp,
    /// Physical force against an adjacent target. `motor` has no
    /// dependency on `social` (same reasoning as `Vocalise`/
    /// `communication`: the crate that owns the consequence depends on
    /// `motor`, not the other way around), so this only names the
    /// *intent* — a tick loop decides whether a target exists and, if
    /// so, calls `social::inflict_injury` itself. See
    /// `docs/mechanics/motor-strike-manipulate-interaction.md`.
    Strike(Direction),
    /// Combine/separate/attach carried or adjacent materials. Same
    /// shape as `Strike`: `motor` names the intent, a tick loop with
    /// access to `materials::interactions` decides the actual physical
    /// consequence.
    Manipulate,
    /// Proximity-based physical contact with another individual — the
    /// precondition for emergent social bonding/reproduction, not a
    /// `Mate` command. Per SPEC-survival-learning.md's "no high-level
    /// commands" rule, this only asserts "I am in contact," never
    /// "reproduce" — whether anything results is entirely up to
    /// `reproduction`'s existing fertility/gestation gating in whatever
    /// tick loop observes two individuals both choosing this action
    /// while adjacent.
    PhysicalInteraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActionIntent {
    pub kind: ActionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    #[error("a dead individual cannot act")]
    IndividualIsDead,
    #[error("target position is outside the region's bounds")]
    OutOfBounds,
    #[error("destination terrain is impassable")]
    ImpassableTerrain,
}

/// Position within a single region's local grid (distinct from
/// `geography::GlobalPosition`, which is cross-region).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalPosition {
    pub x: u32,
    pub y: u32,
}

/// Which terrain types the world currently refuses to let anyone move
/// onto. The default matches `TerrainType::is_passable()`'s built-in
/// rule (deep ocean and mountains), but this is the knob to change it —
/// e.g. to allow movement onto `Mountain` once a future climbing
/// mechanic exists, add it to a custom `MotorConfig` and remove it from
/// `impassable_terrain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotorConfig {
    pub impassable_terrain: HashSet<TerrainType>,
}

impl Default for MotorConfig {
    fn default() -> Self {
        Self {
            impassable_terrain: [TerrainType::DeepOcean, TerrainType::Mountain].into(),
        }
    }
}

/// Evaluate whether `intent` is legal for an actor at `position` within
/// `region`, given whether the actor is currently alive, using the
/// default [`MotorConfig`]. Equivalent to
/// `evaluate_action_with(intent, actor_is_alive, position, region, &MotorConfig::default())`.
pub fn evaluate_action(
    intent: ActionIntent,
    actor_is_alive: bool,
    position: LocalPosition,
    region: &RegionMap,
) -> Result<LocalPosition, ActionError> {
    evaluate_action_with(
        intent,
        actor_is_alive,
        position,
        region,
        &MotorConfig::default(),
    )
}

/// Evaluate whether `intent` is legal for an actor at `position` within
/// `region`, given whether the actor is currently alive and an explicit
/// [`MotorConfig`]. On success for a `Move`, returns the resulting
/// position; every other legal action leaves position unchanged.
pub fn evaluate_action_with(
    intent: ActionIntent,
    actor_is_alive: bool,
    position: LocalPosition,
    region: &RegionMap,
    config: &MotorConfig,
) -> Result<LocalPosition, ActionError> {
    if !actor_is_alive {
        return Err(ActionError::IndividualIsDead);
    }

    match intent.kind {
        ActionKind::Move(direction) => {
            let (dx, dy) = direction.delta();
            let new_x = position.x as i64 + dx;
            let new_y = position.y as i64 + dy;
            if new_x < 0 || new_y < 0 || new_x >= REGION_SIZE as i64 || new_y >= REGION_SIZE as i64
            {
                return Err(ActionError::OutOfBounds);
            }
            let (new_x, new_y) = (new_x as u32, new_y as u32);
            let destination = region.tile_at(new_x, new_y);
            if config.impassable_terrain.contains(&destination.terrain) {
                return Err(ActionError::ImpassableTerrain);
            }
            Ok(LocalPosition { x: new_x, y: new_y })
        }
        // Rotation, grasping, releasing, ingesting, vocalising, resting,
        // and doing nothing don't change position, and (beyond being
        // alive) have no further world-side legality constraint at this
        // stage — deeper legality (is there something to grasp, is
        // there food present to ingest, is the repertoire index valid)
        // depends on inventory/ecology/communication state that this
        // crate doesn't own. An out-of-range `Vocalise` index is a
        // malformed intent for the caller's repertoire to reject
        // (mirrors how `communication::SignalRepertoire::signature_for`
        // already returns `None` rather than panicking) — `motor` has
        // no repertoire to check it against.
        ActionKind::Rotate(_)
        | ActionKind::Grasp
        | ActionKind::Release
        | ActionKind::Ingest
        | ActionKind::Vocalise(_)
        | ActionKind::Rest
        | ActionKind::NoOp
        | ActionKind::Strike(_)
        | ActionKind::Manipulate
        | ActionKind::PhysicalInteraction => Ok(position),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::RegionId;

    fn find_position_with_terrain(region: &RegionMap, passable: bool) -> LocalPosition {
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                if region.tile_at(x, y).terrain.is_passable() == passable {
                    return LocalPosition { x, y };
                }
            }
        }
        panic!("no tile with passable={passable} found in this generated region");
    }

    #[test]
    fn moving_onto_impassable_terrain_is_rejected_by_the_world() {
        let region = geography::generate_region(1, RegionId::new(0));
        let impassable = find_position_with_terrain(&region, false);

        // Approach from whichever adjacent side is in-bounds.
        let (from, direction) = if impassable.x > 0 {
            (
                LocalPosition {
                    x: impassable.x - 1,
                    y: impassable.y,
                },
                Direction::East,
            )
        } else {
            (
                LocalPosition {
                    x: impassable.x + 1,
                    y: impassable.y,
                },
                Direction::West,
            )
        };

        let result = evaluate_action(
            ActionIntent {
                kind: ActionKind::Move(direction),
            },
            true,
            from,
            &region,
        );
        assert_eq!(result, Err(ActionError::ImpassableTerrain));
    }

    #[test]
    fn moving_onto_passable_terrain_succeeds_and_updates_position() {
        let region = geography::generate_region(1, RegionId::new(0));
        // Find two adjacent passable tiles, scanning east-west pairs.
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE - 1 {
                let a = region.tile_at(x, y).terrain.is_passable();
                let b = region.tile_at(x + 1, y).terrain.is_passable();
                if a && b {
                    let result = evaluate_action(
                        ActionIntent {
                            kind: ActionKind::Move(Direction::East),
                        },
                        true,
                        LocalPosition { x, y },
                        &region,
                    );
                    assert_eq!(result, Ok(LocalPosition { x: x + 1, y }));
                    return;
                }
            }
        }
        panic!("no adjacent passable pair found to test movement");
    }

    #[test]
    fn a_dead_individual_cannot_act_regardless_of_the_action_or_terrain() {
        let region = geography::generate_region(1, RegionId::new(0));
        let position = LocalPosition { x: 5, y: 5 };
        for kind in [
            ActionKind::Move(Direction::North),
            ActionKind::Rotate(Direction::North),
            ActionKind::Grasp,
            ActionKind::Release,
            ActionKind::Ingest,
            ActionKind::Vocalise(0),
            ActionKind::Rest,
            ActionKind::NoOp,
        ] {
            let result = evaluate_action(ActionIntent { kind }, false, position, &region);
            assert_eq!(result, Err(ActionError::IndividualIsDead));
        }
    }

    #[test]
    fn vocalising_is_always_legal_for_a_living_individual_and_never_moves_it() {
        let region = geography::generate_region(1, RegionId::new(0));
        let position = LocalPosition { x: 10, y: 10 };
        for signal_index in [0u8, 7, 255] {
            let result = evaluate_action(
                ActionIntent {
                    kind: ActionKind::Vocalise(signal_index),
                },
                true,
                position,
                &region,
            );
            assert_eq!(result, Ok(position));
        }
    }

    #[test]
    fn moving_past_the_region_edge_is_out_of_bounds() {
        let region = geography::generate_region(1, RegionId::new(0));
        let result = evaluate_action(
            ActionIntent {
                kind: ActionKind::Move(Direction::North),
            },
            true,
            LocalPosition { x: 0, y: 0 },
            &region,
        );
        assert_eq!(result, Err(ActionError::OutOfBounds));
    }

    #[test]
    fn evaluate_action_with_default_config_matches_the_plain_evaluate_action_function() {
        let region = geography::generate_region(1, RegionId::new(0));
        let impassable = find_position_with_terrain(&region, false);
        let from = if impassable.x > 0 {
            LocalPosition {
                x: impassable.x - 1,
                y: impassable.y,
            }
        } else {
            LocalPosition {
                x: impassable.x + 1,
                y: impassable.y,
            }
        };
        let direction = if impassable.x > 0 {
            Direction::East
        } else {
            Direction::West
        };
        let intent = ActionIntent {
            kind: ActionKind::Move(direction),
        };

        let via_default_fn = evaluate_action(intent, true, from, &region);
        let via_explicit_default_config =
            evaluate_action_with(intent, true, from, &region, &MotorConfig::default());
        assert_eq!(
            via_default_fn, via_explicit_default_config,
            "the config-struct refactor must not change default behavior"
        );
    }

    #[test]
    fn a_custom_config_can_permit_movement_onto_terrain_the_default_forbids() {
        let region = geography::generate_region(1, RegionId::new(0));
        let impassable_by_default = find_position_with_terrain(&region, false);
        let from = if impassable_by_default.x > 0 {
            LocalPosition {
                x: impassable_by_default.x - 1,
                y: impassable_by_default.y,
            }
        } else {
            LocalPosition {
                x: impassable_by_default.x + 1,
                y: impassable_by_default.y,
            }
        };
        let direction = if impassable_by_default.x > 0 {
            Direction::East
        } else {
            Direction::West
        };
        let intent = ActionIntent {
            kind: ActionKind::Move(direction),
        };

        // Confirm the default really does reject this move first.
        assert_eq!(
            evaluate_action(intent, true, from, &region),
            Err(ActionError::ImpassableTerrain)
        );

        // An empty impassable set permits it — proving this is a real,
        // live knob, not a config struct that's plumbed through and
        // ignored.
        let permissive = MotorConfig {
            impassable_terrain: HashSet::new(),
        };
        assert!(evaluate_action_with(intent, true, from, &region, &permissive).is_ok());
    }

    #[test]
    fn rest_and_no_op_are_always_legal_for_a_living_individual_and_never_move_it() {
        let region = geography::generate_region(1, RegionId::new(0));
        let position = LocalPosition { x: 10, y: 10 };
        for kind in [ActionKind::Rest, ActionKind::NoOp] {
            let result = evaluate_action(ActionIntent { kind }, true, position, &region);
            assert_eq!(result, Ok(position));
        }
    }

    #[test]
    fn strike_manipulate_and_physical_interaction_are_legal_for_a_living_individual_and_never_move_it(
    ) {
        let region = geography::generate_region(1, RegionId::new(0));
        let position = LocalPosition { x: 10, y: 10 };
        for kind in [
            ActionKind::Strike(Direction::North),
            ActionKind::Manipulate,
            ActionKind::PhysicalInteraction,
        ] {
            let result = evaluate_action(ActionIntent { kind }, true, position, &region);
            assert_eq!(result, Ok(position));
        }
    }

    #[test]
    fn a_dead_individual_cannot_strike_manipulate_or_physically_interact() {
        let region = geography::generate_region(1, RegionId::new(0));
        let position = LocalPosition { x: 10, y: 10 };
        for kind in [
            ActionKind::Strike(Direction::South),
            ActionKind::Manipulate,
            ActionKind::PhysicalInteraction,
        ] {
            let result = evaluate_action(ActionIntent { kind }, false, position, &region);
            assert_eq!(result, Err(ActionError::IndividualIsDead));
        }
    }
}
