//! Checkpoint B2's capstone proof: twenty founders per region exist,
//! sense, and attempt actions the world legality-checks, across many
//! ticks, with no panics, no invariant violations, and no unbounded
//! memory growth. This is a cross-crate proof (geography + biology +
//! senses + motor), not any single task's unit tests.

use biology::{generate_founders, BiologicalState};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::RegionId;
use motor::{evaluate_action, ActionIntent, ActionKind, Direction, LocalPosition};
use senses::Observation;

const REGION_COUNT: u64 = 6;
const FOUNDERS_PER_REGION: u32 = 20;
const TICKS: u32 = 5_000;

fn first_passable_tile(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            if region.tile_at(x, y).terrain.is_passable() {
                return LocalPosition { x, y };
            }
        }
    }
    panic!("a generated region must contain at least one passable tile");
}

/// A trivial, brain-free action choice: cycle through a fixed sequence
/// so every action kind this crate defines gets exercised at least
/// once, rather than only ever resting. There's no learning here yet —
/// this proof only needs the world to never panic or corrupt state
/// while *something* is proposing actions.
fn choose_action(tick: u32) -> ActionIntent {
    let kind = match tick % 7 {
        0 => ActionKind::Move(Direction::North),
        1 => ActionKind::Move(Direction::South),
        2 => ActionKind::Move(Direction::East),
        3 => ActionKind::Move(Direction::West),
        4 => ActionKind::Rotate(Direction::North),
        5 => ActionKind::Rest,
        _ => ActionKind::NoOp,
    };
    ActionIntent { kind }
}

#[test]
fn twenty_founders_per_region_sense_and_act_for_many_ticks_without_panicking() {
    for region_index in 0..REGION_COUNT {
        let region_id = RegionId::new(region_index);
        let region_map = generate_region(1234, region_id);
        let founders = generate_founders(1234, region_id, FOUNDERS_PER_REGION);
        assert_eq!(founders.len(), FOUNDERS_PER_REGION as usize);

        let start = first_passable_tile(&region_map);
        let mut biology: Vec<BiologicalState> = founders.iter().map(|f| f.biology).collect();
        let mut positions: Vec<LocalPosition> = vec![start; biology.len()];
        let lifespans: Vec<f32> = founders.iter().map(|f| f.traits.lifespan_ticks).collect();

        for tick in 0..TICKS {
            for i in 0..biology.len() {
                let alive_before = biology[i].is_alive();

                // Sense: a minimal but real observation built from this
                // individual's own biological state, not a stub.
                let mut internal = [0.0; senses::INTERNAL_LEN];
                internal[0] = biology[i].health();
                internal[1] = biology[i].hunger();
                internal[2] = biology[i].thirst();
                internal[3] = biology[i].energy();
                let observation = Observation::new(
                    internal,
                    [0.0; senses::VISUAL_LEN],
                    [0.0; senses::AUDITORY_LEN],
                    [0.0; senses::TACTILE_LEN],
                    [0.0; senses::SMELL_LEN],
                );
                assert!(observation.is_compatible_encoding());

                // Act: the world, not the chooser, decides legality.
                let intent = choose_action(tick);
                let result = evaluate_action(intent, alive_before, positions[i], &region_map);
                match result {
                    Ok(new_position) => positions[i] = new_position,
                    Err(_) => {
                        // Illegal or dead-individual actions are
                        // rejected, never panicked on, and never
                        // silently mutate position.
                    }
                }

                // Age only applies to the living; a dead individual's
                // mutators must keep rejecting, not panic.
                if alive_before {
                    biology[i].advance_age(1.0, lifespans[i]).unwrap();
                } else {
                    assert_eq!(
                        biology[i].advance_age(1.0, lifespans[i]),
                        Err(biology::DeadIndividualError)
                    );
                }

                // Invariants, checked every tick, not just at the end.
                assert!((0.0..=1.0).contains(&biology[i].health()));
                assert!(positions[i].x < REGION_SIZE && positions[i].y < REGION_SIZE);
            }
        }

        // No unbounded growth: exactly one BiologicalState and one
        // position per founder, for the whole run — nothing accumulated
        // per tick.
        assert_eq!(biology.len(), FOUNDERS_PER_REGION as usize);
        assert_eq!(positions.len(), FOUNDERS_PER_REGION as usize);
    }
}
