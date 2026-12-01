//! Checkpoint B3's capstone proof: both brain types run against real
//! biology/ecology/motor as one on-policy SARSA tick loop, and the
//! reward signal genuinely reflects biological consequences — not a
//! mocked reward, not a brain-free action chooser (that was B2's
//! capstone). This test wires B3.1-B3.4 together for the first time.
//!
//! Scope note: this proves the *wiring* is correct and reward tracks
//! real biological deltas. It does not re-prove SARSA's update formula
//! (brain-tabular's own unit tests already pin that exactly) and it
//! does not attempt to show learned behavior outperforms random
//! (that's B5.3's scientific-comparison job, with many more ticks and
//! statistical reporting across seeds).

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders, BiologicalDelta,
    BiologicalState, MetabolicConfig, RewardWeights,
};
use brain_api::{Brain, Experience};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid, ResourceKind};
use geography::{generate_region, RegionMap, REGION_SIZE};
use motor::{evaluate_action, ActionIntent, ActionKind, Direction, LocalPosition};
use senses::Observation;

mod common;
use common::first_passable_tile;

/// Per-tick passive biological drift, applied regardless of action.
/// Small enough that a founder with a multi-thousand-tick lifespan
/// doesn't starve purely from existing; large enough that *not* eating
/// for a while is measurably worse than eating.
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;

/// How many tiles away a forager can sense a food patch. Matches
/// `applications/experiment-runner/src/cognitive_evolution_experiment.rs`'s
/// value — real hunter-gatherer foraging (SPEC-survival-learning.md
/// §14.2/§17): food is perceived by relative direction/distance/
/// abundance, never a region-wide semantic quantity, and is only
/// reachable by actually moving to it.
const FOOD_SENSING_RANGE: u32 = 12;

/// How much energy one unit of consumed food restores, in addition to
/// the equivalent hunger reduction — split by
/// `ResourceKind::is_hunted`, mirroring
/// `crates/simulation-core::energy_restored_per_unit_food` (duplicated
/// rather than shared — this test deliberately runs its own tick loop
/// to prove the wiring independently, per this file's module doc).
/// `Ingest` succeeding at a real food patch must restore energy, not
/// just hunger, or finding food never actually helps an individual
/// survive longer regardless of brain quality.
fn energy_restored_per_unit_food(kind: ResourceKind) -> f32 {
    if kind.is_hunted() {
        0.12
    } else {
        0.05
    }
}

/// Real hunter-gatherer foraging (`ecology::ForagingGrid`): `Ingest`
/// only succeeds if the individual is standing on an actual food patch
/// at its current tile — a region-wide shared pool is no longer the
/// mechanic.
fn apply_tick(
    biology: &mut BiologicalState,
    lifespan_ticks: f32,
    action: ActionIntent,
    position: LocalPosition,
    food: &mut ForagingGrid,
) {
    if !biology.is_alive() {
        return;
    }
    // Passive drift first, so even a NoOp tick has a real consequence
    // to measure a reward against.
    let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
    let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);

    if matches!(action.kind, ActionKind::Ingest) {
        let (consumed, kind) = food.consume_at_with_kind(position.x, position.y, 0.3);
        if let Some(kind) = kind.filter(|_| consumed > 0.0) {
            let _ = biology.adjust_hunger(-consumed);
            let _ = biology.adjust_energy(consumed * energy_restored_per_unit_food(kind));
        }
    }

    apply_metabolic_consequences(biology, &MetabolicConfig::default());

    if biology.is_alive() {
        let _ = biology.advance_age(1.0, lifespan_ticks);
    }
}

/// Smell is shorter-range than sight: only a signal within this
/// fraction of the forage-sensing range is close enough to register
/// in the smell channel too.
const SMELL_RANGE_FRACTION: f32 = 0.25;

fn sense(biology: &BiologicalState, forage_signal: Option<ForageSignal>) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    let mut visual = [0.0; senses::VISUAL_LEN];
    let mut smell = [0.0; senses::SMELL_LEN];
    // Relative direction/distance/abundance of the nearest sensed food
    // patch — never a semantic "food_nearby: bool" shortcut, and
    // `None` (all zeros) if nothing is within sensing range.
    if let Some(signal) = forage_signal {
        visual[0] = signal.direction_x;
        visual[1] = signal.direction_y;
        visual[2] = signal.distance_fraction;
        visual[3] = signal.abundance_fraction;
        if signal.distance_fraction <= SMELL_RANGE_FRACTION {
            smell[0] = signal.direction_x;
            smell[1] = signal.direction_y;
            smell[2] = signal.abundance_fraction;
        }
    }
    Observation::new(
        internal,
        visual,
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
        smell,
    )
}

/// One individual's in-flight (observation, action, reward) awaiting
/// the next tick's (observation, action) to complete an on-policy SARSA
/// `learn()` call — true step-to-step chaining, not every tick treated
/// as its own terminal episode.
struct Pending {
    observation: Observation,
    action: ActionIntent,
    reward: f32,
}

struct Individual {
    biology: BiologicalState,
    lifespan_ticks: f32,
    position: LocalPosition,
    brain: Box<dyn Brain>,
    pending: Option<Pending>,
}

/// Runs `founders_per_region` individuals, each with a fresh brain from
/// `brain_factory`, across `regions` regions for `ticks` ticks each. This
/// is the shared wiring both brain-type tests below drive — the only
/// difference between them is which closure they pass in.
fn run_population(
    seed: u64,
    regions: u64,
    founders_per_region: u32,
    ticks: u32,
    brain_factory: impl Fn(u64) -> Box<dyn Brain>,
) {
    for region_index in 0..regions {
        let region_id = identifiers::RegionId::new(region_index);
        let region_map = generate_region(seed, region_id);
        let founders = generate_founders(seed, region_id, founders_per_region);
        let start = first_passable_tile(&region_map);

        let mut food = ForagingGrid::generate(&region_map, &ForagingConfig::default(), seed);
        let mut individuals: Vec<Individual> = founders
            .iter()
            .enumerate()
            .map(|(i, f)| Individual {
                biology: f.biology,
                lifespan_ticks: f.traits.lifespan_ticks,
                position: start,
                brain: brain_factory(seed ^ (i as u64).wrapping_mul(0x9E3779B97F4A7C15)),
                pending: None,
            })
            .collect();

        for _tick in 0..ticks {
            food.regenerate_all();
            for ind in individuals.iter_mut() {
                if !ind.biology.is_alive() {
                    continue;
                }
                let forage_signal =
                    food.nearest_within(ind.position.x, ind.position.y, FOOD_SENSING_RANGE);
                let observation = sense(&ind.biology, forage_signal);
                assert!(
                    observation.is_compatible_encoding(),
                    "observation must always be the current encoding version"
                );
                let action = ind.brain.decide(&observation);

                // Complete the PREVIOUS tick's learning step now that
                // this tick's (observation, action) are known.
                if let Some(prev) = ind.pending.take() {
                    ind.brain.learn(&Experience {
                        observation: prev.observation,
                        action: prev.action,
                        reward: prev.reward,
                        next_observation: observation,
                        next_action: Some(action),
                        terminal: false,
                    });
                }

                let before = ind.biology;
                // The world decides legality; a dead individual cannot
                // act and a move onto impassable/out-of-bounds terrain
                // is rejected — exactly as in B2, just now driven by a
                // real brain's proposal instead of a fixed cycle.
                if let Ok(new_position) = evaluate_action(action, true, ind.position, &region_map) {
                    ind.position = new_position;
                }
                apply_tick(
                    &mut ind.biology,
                    ind.lifespan_ticks,
                    action,
                    ind.position,
                    &mut food,
                );
                let after = ind.biology;

                let delta = BiologicalDelta::between(&before, &after);
                let reward = calculate_reward(&delta, &RewardWeights::default());
                assert!(reward.is_finite(), "reward must never be NaN/infinite");

                if after.is_alive() {
                    ind.pending = Some(Pending {
                        observation,
                        action,
                        reward,
                    });
                } else {
                    // Terminal transition: close out this individual's
                    // learning with next_action=None, future value 0.
                    ind.brain.learn(&Experience {
                        observation,
                        action,
                        reward,
                        next_observation: observation,
                        next_action: None,
                        terminal: true,
                    });
                    ind.pending = None;
                }

                // Invariants, every tick, not just at the end.
                assert!((0.0..=1.0).contains(&ind.biology.health()));
                assert!(ind.position.x < REGION_SIZE && ind.position.y < REGION_SIZE);
            }
            // Per-patch quantity/capacity bounds are `ForagingGrid`'s
            // own invariant, already proven by its unit tests in
            // `crates/ecology/src/foraging.rs` — nothing new to assert
            // here now that food is per-tile rather than one pool.
        }

        assert_eq!(individuals.len(), founders_per_region as usize);
    }
}

#[test]
fn tabular_sarsa_brain_runs_against_real_biology_ecology_motor_without_panicking() {
    run_population(1, 2, 20, 2_000, |seed| {
        Box::new(brain_tabular::TabularBrain::with_defaults(seed))
    });
}

#[test]
fn random_control_brain_runs_against_real_biology_ecology_motor_without_panicking() {
    run_population(2, 2, 20, 2_000, |seed| {
        Box::new(brain_random::RandomBrain::new(seed))
    });
}

/// Generate a `ForagingGrid` for `region` and return it together with
/// the coordinates of a tile it actually placed a patch on. Scans
/// deterministically (same pattern as `ecology::foraging`'s own tests)
/// rather than assuming `(0, 0)` has food, since placement is
/// probabilistic.
fn grid_with_a_guaranteed_patch(region: &RegionMap, seed: u64) -> (ForagingGrid, LocalPosition) {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            let mut probe = ForagingGrid::generate(region, &ForagingConfig::default(), seed);
            if probe.consume_at(x, y, 1_000.0) > 0.0 {
                let grid = ForagingGrid::generate(region, &ForagingConfig::default(), seed);
                return (grid, LocalPosition { x, y });
            }
        }
    }
    panic!("no seed/region combination placed any patch — ForagingConfig::default() changed?");
}

/// Generate a `ForagingGrid` that deliberately places no food anywhere
/// in `region` — stands in for "no patch here at all" in tests that
/// need to contrast eating with not eating.
fn grid_with_no_food(region: &RegionMap, seed: u64) -> ForagingGrid {
    ForagingGrid::generate(
        region,
        &ForagingConfig {
            placement_probability: 0.0,
            ..ForagingConfig::default()
        },
        seed,
    )
}

#[test]
fn eating_when_hungry_produces_a_measurably_higher_reward_than_not_eating() {
    // Direct, non-stochastic proof that reward tracks a real biological
    // consequence of a real action, using the real reward module — not
    // dependent on either brain's exploration behavior to happen to eat.
    let region_id = identifiers::RegionId::new(0);
    let region_map = generate_region(50, region_id);
    let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

    let mut hungry_ate = BiologicalState::founder(biology::Sex::Female);
    hungry_ate.adjust_hunger(0.5).unwrap();
    let before_ate = hungry_ate;
    apply_tick(
        &mut hungry_ate,
        100_000.0,
        ActionIntent {
            kind: ActionKind::Ingest,
        },
        patch_position,
        &mut food,
    );
    let reward_ate = calculate_reward(
        &BiologicalDelta::between(&before_ate, &hungry_ate),
        &RewardWeights::default(),
    );

    let mut hungry_rested = BiologicalState::founder(biology::Sex::Female);
    hungry_rested.adjust_hunger(0.5).unwrap();
    let before_rested = hungry_rested;
    // An empty-looking grid (same region, but a config placing nothing)
    // stands in for "no food here" — a position with no patch at all.
    let mut no_food = grid_with_no_food(&region_map, 50);
    apply_tick(
        &mut hungry_rested,
        100_000.0,
        ActionIntent {
            kind: ActionKind::NoOp,
        },
        patch_position,
        &mut no_food,
    );
    let reward_rested = calculate_reward(
        &BiologicalDelta::between(&before_rested, &hungry_rested),
        &RewardWeights::default(),
    );

    assert!(
        reward_ate > reward_rested,
        "eating with food available ({reward_ate}) must score higher than resting with none \
         ({reward_rested}) — reward must reflect the real biological consequence"
    );
}

#[test]
fn ingest_with_no_food_patch_at_the_current_tile_restores_neither_hunger_nor_energy() {
    let region_id = identifiers::RegionId::new(0);
    let region_map = generate_region(50, region_id);
    let mut empty = grid_with_no_food(&region_map, 50);

    let mut biology = BiologicalState::founder(biology::Sex::Female);
    biology.adjust_hunger(0.5).unwrap();
    biology.adjust_energy(-0.5).unwrap();
    let before = biology;

    apply_tick(
        &mut biology,
        100_000.0,
        ActionIntent {
            kind: ActionKind::Ingest,
        },
        LocalPosition { x: 0, y: 0 },
        &mut empty,
    );

    // Only the passive per-tick drift should have moved these fields —
    // no restoration from an `Ingest` that found nothing to eat.
    assert!(
        (biology.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs() < 1e-6,
        "hunger must only reflect passive drift, not a phantom restoration"
    );
    assert!(
        (biology.energy() - (before.energy() - METABOLIC_ENERGY_PER_TICK)).abs() < 1e-6,
        "energy must only reflect passive drift, not a phantom restoration"
    );
}

#[test]
fn ingest_at_a_real_food_patch_restores_both_hunger_and_energy() {
    let region_id = identifiers::RegionId::new(0);
    let region_map = generate_region(50, region_id);
    let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

    let mut biology = BiologicalState::founder(biology::Sex::Female);
    biology.adjust_hunger(0.5).unwrap();
    biology.adjust_energy(-0.5).unwrap();
    let before = biology;

    apply_tick(
        &mut biology,
        100_000.0,
        ActionIntent {
            kind: ActionKind::Ingest,
        },
        patch_position,
        &mut food,
    );

    assert!(
        biology.hunger() < before.hunger(),
        "hunger must decrease after eating real food ({} -> {})",
        before.hunger(),
        biology.hunger()
    );
    assert!(
        biology.energy() > before.energy(),
        "energy must be restored after eating real food ({} -> {}) — this is the \
         previously-missing energy-restoration mechanic",
        before.energy(),
        biology.energy()
    );
}

/// A deliberately misbehaving brain: always proposes the one action
/// most likely to be illegal in context (moving off the region's
/// northern edge from the origin tile). The world, not this brain, must
/// be the thing that keeps it from ever actually leaving the region.
struct AlwaysIllegalMoveBrain;

impl Brain for AlwaysIllegalMoveBrain {
    fn decide(&mut self, _observation: &Observation) -> ActionIntent {
        ActionIntent {
            kind: ActionKind::Move(Direction::North),
        }
    }
    fn learn(&mut self, _experience: &Experience) {}
    fn snapshot(&self) -> brain_api::BrainSnapshot {
        brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Random,
            payload: Vec::new(),
        }
    }
}

#[test]
fn a_brain_that_always_proposes_an_illegal_move_is_still_rejected_by_the_world_every_time() {
    let region_id = identifiers::RegionId::new(0);
    let region_map = generate_region(1, region_id);
    let mut position = LocalPosition { x: 3, y: 0 }; // already at the northern edge
    let mut brain: Box<dyn Brain> = Box::new(AlwaysIllegalMoveBrain);
    let observation = Observation::zeroed();

    for _ in 0..500 {
        let action = brain.decide(&observation);
        match evaluate_action(action, true, position, &region_map) {
            Ok(new_position) => position = new_position,
            Err(motor::ActionError::OutOfBounds) => {
                // Expected: the world rejects it, position is untouched.
            }
            Err(other) => panic!("expected OutOfBounds, got {other:?}"),
        }
        assert_eq!(
            position,
            LocalPosition { x: 3, y: 0 },
            "an illegal move must never change position, no matter how many times it's retried"
        );
    }
}
