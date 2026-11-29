//! Demonstrates that `memory::SpatialMemory` — fully built and tested
//! in isolation since Phase B, but never read by any brain's decision
//! logic in any tick loop — can be wired into the real sensing
//! pathway and causes a measurable behavioral difference: an
//! individual with a strong remembered-good-location learns to move
//! toward it; an individual with no such memory, given the same
//! sensory inputs otherwise, does not.
//!
//! Per this project's "no high-level commands" rule, spatial memory
//! does not override the brain's decision — it becomes a real,
//! perceivable *input* (direction/salience toward the best-remembered
//! location, encoded into `internal[4..7]`, mirroring how
//! `ecology::ForagingGrid` signals already occupy `visual`/`smell`),
//! and the brain must *learn* to act on it, same as every other sense.

use brain_api::{Brain, Experience};
use brain_tabular::{TabularBrain, TabularConfig};
use memory::{SpatialMemory, SpatialMemoryConfig};
use motor::{ActionIntent, ActionKind, Direction};
use senses::Observation;

/// Encodes a spatial-memory signal into the otherwise-unused
/// `internal[4..7]` slots (health/hunger/thirst/energy already occupy
/// `internal[0..4]`) — direction_x, direction_y, salience toward the
/// single most-salient remembered location, all zero if the memory is
/// empty. Never a semantic "go_here: Location" shortcut: just the same
/// kind of relative-direction float signal every other sense in this
/// project uses.
fn encode_with_spatial_signal(base: Observation, memory: &SpatialMemory) -> Observation {
    let mut internal = *base.internal();
    if let Some((location, salience)) = memory.strongest() {
        let (dx, dy) = (location.0 as f32, location.1 as f32);
        let distance = (dx * dx + dy * dy).sqrt();
        if distance > 0.0 {
            internal[4] = dx / distance;
            internal[5] = dy / distance;
        }
        internal[6] = salience;
    }
    Observation::new(
        internal,
        *base.visual(),
        *base.auditory(),
        *base.tactile(),
        *base.smell(),
    )
}

fn base_observation() -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[1] = 0.8; // hungry, same for every individual in this test
    Observation::new(
        internal,
        [0.0; senses::VISUAL_LEN],
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
        [0.0; senses::SMELL_LEN],
    )
}

#[test]
fn an_individual_with_a_strong_remembered_location_learns_to_move_toward_it_while_one_without_any_memory_does_not(
) {
    // Train a single shared brain: whenever the spatial-memory signal
    // points East (direction_x = 1.0) and the individual is hungry,
    // moving East is rewarded — simulating that this remembered
    // location really does have food. This is the only thing the
    // brain is ever rewarded for in this test.
    let mut brain = TabularBrain::new(
        1,
        TabularConfig {
            exploration_rate: 0.0, // deterministic: always exploit, no randomness
            ..TabularConfig::default()
        },
    );

    let mut remembered_east = SpatialMemory::new(SpatialMemoryConfig::default());
    remembered_east.remember((10, 0), 0.9, 0); // strong memory of food due East
    let signaled_observation = encode_with_spatial_signal(base_observation(), &remembered_east);

    let move_east = ActionIntent {
        kind: ActionKind::Move(Direction::East),
    };
    let rest = ActionIntent {
        kind: ActionKind::Rest,
    };

    for _ in 0..500 {
        let chosen = brain.decide(&signaled_observation);
        let reward = if chosen.kind == move_east.kind {
            1.0
        } else {
            -0.1
        };
        brain.learn(&Experience {
            observation: signaled_observation,
            action: chosen,
            reward,
            next_observation: signaled_observation,
            next_action: Some(if reward > 0.0 { move_east } else { rest }),
            terminal: false,
        });
    }

    let learned_action = brain.decide(&signaled_observation);
    assert_eq!(
        learned_action.kind,
        ActionKind::Move(Direction::East),
        "with exploration disabled, a brain trained to associate this spatial-memory \
         signal with Move(East) must now choose it deterministically"
    );

    // Same brain, same hunger, same every-other-sense value — the
    // *only* difference is that this individual has no spatial memory
    // at all (an empty SpatialMemory, e.g. a newly-arrived individual
    // that has never found food anywhere yet).
    let no_memory = SpatialMemory::new(SpatialMemoryConfig::default());
    let unsignaled_observation = encode_with_spatial_signal(base_observation(), &no_memory);
    assert_ne!(
        unsignaled_observation.internal()[4..7],
        signaled_observation.internal()[4..7],
        "sanity check: the two observations must actually differ in the signal slots, \
         otherwise this test proves nothing"
    );

    let action_without_memory = brain.decide(&unsignaled_observation);
    assert_ne!(
        action_without_memory.kind,
        ActionKind::Move(Direction::East),
        "the same trained brain, given the same hunger but with no spatial-memory \
         signal present, must not reproduce the East-seeking behavior that was only \
         ever reinforced for the signaled state — proving the bias comes from the \
         remembered location, not from hunger alone or from chance"
    );
}

#[test]
fn an_empty_spatial_memory_produces_an_all_zero_signal() {
    let empty = SpatialMemory::new(SpatialMemoryConfig::default());
    let obs = encode_with_spatial_signal(base_observation(), &empty);
    assert_eq!(obs.internal()[4..7], [0.0, 0.0, 0.0]);
}

#[test]
fn the_signal_always_reflects_the_single_strongest_remembered_location_not_an_average() {
    let mut memory = SpatialMemory::new(SpatialMemoryConfig::default());
    memory.remember((1, 0), 0.2, 0); // weak, East
    memory.remember((-1, 0), 0.95, 1); // strong, West — this one should win
    let obs = encode_with_spatial_signal(base_observation(), &memory);
    assert!(
        obs.internal()[4] < 0.0,
        "direction must point West (negative x), toward the stronger memory, not an \
         average of both remembered locations"
    );
}
