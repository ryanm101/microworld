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
use ecology::ResourcePool;
use geography::{generate_region, RegionMap, REGION_SIZE};
use motor::{evaluate_action, ActionIntent, ActionKind, Direction, LocalPosition};
use senses::Observation;

/// Per-tick passive biological drift, applied regardless of action.
/// Small enough that a founder with a multi-thousand-tick lifespan
/// doesn't starve purely from existing; large enough that *not* eating
/// for a while is measurably worse than eating.
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;

/// This test's only new "mechanic": `Ingest` draws from one shared
/// per-region food pool and reduces hunger proportionally to how much
/// was actually available. This is deliberately minimal — real spatial
/// resource placement (per-tile pools, geography-aware foraging) is a
/// future task, not something this checkpoint needs to invent.
fn apply_tick(
    biology: &mut BiologicalState,
    lifespan_ticks: f32,
    action: ActionIntent,
    food: &mut ResourcePool,
) {
    if !biology.is_alive() {
        return;
    }
    // Passive drift first, so even a NoOp tick has a real consequence
    // to measure a reward against.
    let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
    let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);

    if matches!(action.kind, ActionKind::Ingest) {
        let consumed = food.consume(0.3);
        if consumed > 0.0 {
            let _ = biology.adjust_hunger(-consumed);
        }
    }
    food.regenerate();

    apply_metabolic_consequences(biology, &MetabolicConfig::default());

    if biology.is_alive() {
        let _ = biology.advance_age(1.0, lifespan_ticks);
    }
}

fn sense(biology: &BiologicalState, food: &ResourcePool) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    let mut visual = [0.0; senses::VISUAL_LEN];
    // A continuous sensed magnitude (fraction of the pool remaining),
    // not a semantic "food_nearby: bool" shortcut.
    visual[0] = food.quantity() / food.capacity();
    Observation::new(
        internal,
        visual,
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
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

        let mut food = ResourcePool::new(ecology::ResourceKind::Fruit, 50.0, 100.0, 0.05);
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
            for ind in individuals.iter_mut() {
                if !ind.biology.is_alive() {
                    continue;
                }
                let observation = sense(&ind.biology, &food);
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
                apply_tick(&mut ind.biology, ind.lifespan_ticks, action, &mut food);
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
            assert!(food.quantity() >= 0.0 && food.quantity() <= food.capacity());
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

#[test]
fn eating_when_hungry_produces_a_measurably_higher_reward_than_not_eating() {
    // Direct, non-stochastic proof that reward tracks a real biological
    // consequence of a real action, using the real reward module — not
    // dependent on either brain's exploration behavior to happen to eat.
    let mut hungry_ate = BiologicalState::founder(biology::Sex::Female);
    hungry_ate.adjust_hunger(0.5).unwrap();
    let before_ate = hungry_ate;
    let mut food = ResourcePool::new(ecology::ResourceKind::Fruit, 50.0, 100.0, 0.05);
    apply_tick(
        &mut hungry_ate,
        100_000.0,
        ActionIntent {
            kind: ActionKind::Ingest,
        },
        &mut food,
    );
    let reward_ate = calculate_reward(
        &BiologicalDelta::between(&before_ate, &hungry_ate),
        &RewardWeights::default(),
    );

    let mut hungry_rested = BiologicalState::founder(biology::Sex::Female);
    hungry_rested.adjust_hunger(0.5).unwrap();
    let before_rested = hungry_rested;
    let mut no_food = ResourcePool::new(ecology::ResourceKind::Fruit, 0.0, 100.0, 0.0);
    apply_tick(
        &mut hungry_rested,
        100_000.0,
        ActionIntent {
            kind: ActionKind::NoOp,
        },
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
