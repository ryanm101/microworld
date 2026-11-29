//! Culture experiment: master acceptance criterion "learned behaviour
//! persists across generations." This is explicitly NOT about genetic
//! inheritance (hard rule: acquired memory/knowledge is never passed
//! through `genome`/`reproduction` — a newborn always starts with
//! empty `AssociativeMemory`, per `reproduction`'s own module doc).
//! It is about *social* transmission: a learned sound->outcome
//! association (the same mechanism `communication_experiment.rs` uses)
//! that generation-0 founders start with, maintained — or not — by the
//! living population as founders die and newborns who never met a
//! founder are born and grow up in the same environment.
//!
//! Scope limit, named honestly: this measures *persistence* of the
//! association's population-wide prevalence, not a clean isolation of
//! "imitation of a specific demonstrator" versus "every individual
//! independently re-learns the same real environmental correlation."
//! Both are a form of culture in the sense this criterion means
//! (socially-maintained vs. individually-innate), but they are
//! different causal claims — this experiment cannot distinguish them
//! and does not claim to.

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders_with, BiologicalDelta,
    BiologicalState, LifespanRange, MetabolicConfig, RewardWeights, Sex, Traits,
};
use brain_api::{Brain, Experience};
use communication::{
    observe_signal_outcome, perceive, PerceivedSignal, PropagationConfig, SignalId,
    SignalRepertoire, VocalSignal, SIGNATURE_DIM,
};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid};
use genome::MutationConfig;
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::{IndividualId, RegionId};
use memory::{AssociativeMemory, AssociativeMemoryConfig};
use motor::{evaluate_action, ActionError, ActionIntent, ActionKind, LocalPosition};
use reproduction::{can_conceive, give_birth, FertilityConfig, Pregnancy};
use senses::Observation;

pub const DEFAULT_POPULATION: u32 = 12;
pub const DEFAULT_TICKS: u32 = 6_000;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
const FOOD_SENSING_RANGE: u32 = 12;
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
const FOOD_SIGNAL: SignalId = SignalId(3);
/// Same threshold `communication_experiment.rs` uses for "has this
/// individual learned the association."
const POSITIVE_PREDICTION_THRESHOLD: f32 = 0.05;
/// Short, deliberately calibrated for fast generational turnover —
/// nothing to do with `SPEC-survival-learning.md`'s founder-lifespan
/// defaults (20,000-100,000 ticks), which would never turn over a
/// generation within a tractable experiment.
fn culture_lifespan_range() -> LifespanRange {
    LifespanRange {
        min_ticks: 150.0,
        max_ticks: 350.0,
    }
}
/// Carrying capacity for this single-region, no-predator experiment —
/// see the comment at the reproduction site for why this is needed.
/// Four times the starting population leaves real room for growth and
/// generational churn while keeping memory/CPU bounded.
const CARRYING_CAPACITY: usize = (DEFAULT_POPULATION as usize) * 4;

fn culture_fertility_config() -> FertilityConfig {
    FertilityConfig {
        min_fertility_trait: 0.3,
        gestation_ticks: 80,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Snapshot {
    pub tick: u64,
    pub population: u32,
    pub with_association: u32,
    pub min_generation_alive: Option<u32>,
    pub max_generation_alive: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct CultureRunMetrics {
    pub snapshots: Vec<Snapshot>,
    /// First tick at which no generation-0 (founder) individual remains
    /// alive. `None` if founders never fully died out during the run.
    pub all_founders_dead_at: Option<u64>,
}

impl CultureRunMetrics {
    /// Fraction of the living population carrying the association at
    /// the final recorded snapshot. `None` if the population went
    /// extinct (no living individuals to measure).
    pub fn final_prevalence(&self) -> Option<f64> {
        let last = self.snapshots.last()?;
        if last.population == 0 {
            None
        } else {
            Some(f64::from(last.with_association) / f64::from(last.population))
        }
    }

    /// Prevalence among living individuals strictly *after* the tick
    /// all founders died, averaged across snapshots in that window.
    /// `None` if founders never died out, or the population went
    /// extinct before/at that point.
    pub fn post_founder_prevalence(&self) -> Option<f64> {
        let cutoff = self.all_founders_dead_at?;
        let post: Vec<&Snapshot> = self
            .snapshots
            .iter()
            .filter(|s| s.tick > cutoff && s.population > 0)
            .collect();
        if post.is_empty() {
            return None;
        }
        let sum: f64 = post
            .iter()
            .map(|s| f64::from(s.with_association) / f64::from(s.population))
            .sum();
        Some(sum / post.len() as f64)
    }
}

struct Individual {
    id: IndividualId,
    position: LocalPosition,
    traits: Traits,
    biology: BiologicalState,
    brain: brain_tabular::TabularBrain,
    memory: AssociativeMemory,
    pending: Option<Pending>,
    pregnancy: Option<Pregnancy>,
    generation: u32,
}

struct Pending {
    observation: Observation,
    action: ActionIntent,
    reward: f32,
}

struct BufferedSignal {
    signal: VocalSignal,
    producer_index: usize,
}

fn first_passable_tile(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            let pos = LocalPosition { x, y };
            if evaluate_action(
                ActionIntent {
                    kind: ActionKind::NoOp,
                },
                true,
                pos,
                region,
            )
            .is_ok()
            {
                return pos;
            }
        }
    }
    LocalPosition { x: 0, y: 0 }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn build_observation(
    biology: &BiologicalState,
    forage_signal: Option<ForageSignal>,
    auditory_signature: Option<[f32; SIGNATURE_DIM]>,
) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    let mut visual = [0.0; senses::VISUAL_LEN];
    if let Some(signal) = forage_signal {
        visual[0] = signal.direction_x;
        visual[1] = signal.direction_y;
        visual[2] = signal.distance_fraction;
        visual[3] = signal.abundance_fraction;
    }
    let mut auditory = [0.0; senses::AUDITORY_LEN];
    if let Some(sig) = auditory_signature {
        auditory[0..SIGNATURE_DIM].copy_from_slice(&sig);
    }
    Observation::new(
        internal,
        visual,
        auditory,
        [0.0; senses::TACTILE_LEN],
        [0.0; senses::SMELL_LEN],
    )
}

/// A fixed, strongly-positive signature->outcome pairing representing
/// "this individual already knows the association" — a founder-only
/// shortcut (newborns are never granted this; see module doc) standing
/// in for "generation 0 starts with the learned cultural knowledge."
fn seed_known_association(memory: &mut AssociativeMemory, repertoire: &SignalRepertoire) {
    let signature = repertoire
        .signature_for(FOOD_SIGNAL)
        .expect("FOOD_SIGNAL id is within the default repertoire size");
    for tick in 0..20 {
        observe_signal_outcome(
            memory,
            &PerceivedSignal {
                signal_id: FOOD_SIGNAL,
                acoustic_signature: signature,
                perceived_intensity: 1.0,
                distance: 0.0,
            },
            1.0,
            tick,
        );
    }
}

/// Runs one culture-persistence experiment for `seed` over `ticks`.
#[allow(clippy::too_many_lines)]
pub fn run_culture_experiment(seed: u64, ticks: u32, population: u32) -> CultureRunMetrics {
    let region_id = RegionId::new(0);
    let map = generate_region(seed, region_id);
    let start = first_passable_tile(&map);
    let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
    let metabolic_config = MetabolicConfig::default();
    let propagation_config = PropagationConfig::default();
    let repertoire = SignalRepertoire::default_size();
    let fertility_config = culture_fertility_config();
    let lifespan_range = culture_lifespan_range();
    let mutation_config = MutationConfig::default();

    let founders = generate_founders_with(seed, region_id, population, &lifespan_range);
    let mut next_individual_id = population as u64 + 1_000_000;

    let mut individuals: Vec<Individual> = founders
        .into_iter()
        .map(|founder| {
            let mut memory = AssociativeMemory::new(AssociativeMemoryConfig::default());
            // Every generation-0 founder starts "knowing" the
            // association — the starting cultural state this
            // experiment asks whether the population maintains.
            seed_known_association(&mut memory, &repertoire);
            Individual {
                id: founder.id,
                position: start,
                traits: founder.traits,
                biology: founder.biology,
                brain: brain_tabular::TabularBrain::with_defaults(
                    seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15),
                ),
                memory,
                pending: None,
                pregnancy: None,
                generation: 0,
            }
        })
        .collect();

    let mut incoming: Vec<BufferedSignal> = Vec::new();
    let mut snapshots = Vec::new();
    let mut all_founders_dead_at: Option<u64> = None;
    const SNAPSHOT_INTERVAL: u64 = 200;

    for tick in 0..ticks as u64 {
        food.regenerate_all();
        let mut next_incoming: Vec<BufferedSignal> = Vec::new();

        #[allow(clippy::needless_range_loop)]
        for idx in 0..individuals.len() {
            if !individuals[idx].biology.is_alive() {
                continue;
            }

            let mut perceived_this_tick: Option<([f32; SIGNATURE_DIM], f32)> = None;
            for buffered in &incoming {
                if buffered.producer_index == idx {
                    continue;
                }
                if let Some(perceived) = perceive(
                    &buffered.signal,
                    region_id,
                    individuals[idx].position,
                    &propagation_config,
                ) {
                    perceived_this_tick =
                        Some((perceived.acoustic_signature, perceived.perceived_intensity));
                    break;
                }
            }

            let forage_signal = food.nearest_within(
                individuals[idx].position.x,
                individuals[idx].position.y,
                FOOD_SENSING_RANGE,
            );
            let observation = build_observation(
                &individuals[idx].biology,
                forage_signal,
                perceived_this_tick.map(|(sig, _)| sig),
            );
            let action = individuals[idx].brain.decide(&observation);

            if let Some(prev) = individuals[idx].pending.take() {
                individuals[idx].brain.learn(&Experience {
                    observation: prev.observation,
                    action: prev.action,
                    reward: prev.reward,
                    next_observation: observation,
                    next_action: Some(action),
                    terminal: false,
                });
            }

            if let ActionKind::Move(_) = action.kind {
                match evaluate_action(action, true, individuals[idx].position, &map) {
                    Ok(new_position) => individuals[idx].position = new_position,
                    Err(ActionError::OutOfBounds | ActionError::ImpassableTerrain) => {}
                    Err(ActionError::IndividualIsDead) => {
                        unreachable!("already checked is_alive above")
                    }
                }
            } else {
                let _ = evaluate_action(action, true, individuals[idx].position, &map);
            }

            let before = individuals[idx].biology;
            let _ = individuals[idx]
                .biology
                .adjust_hunger(METABOLIC_HUNGER_PER_TICK);
            let _ = individuals[idx]
                .biology
                .adjust_energy(-METABOLIC_ENERGY_PER_TICK);
            let mut ate = false;
            if matches!(action.kind, ActionKind::Ingest) {
                let consumed = food.consume_at(
                    individuals[idx].position.x,
                    individuals[idx].position.y,
                    0.3,
                );
                if consumed > 0.0 {
                    ate = true;
                    let _ = individuals[idx].biology.adjust_hunger(-consumed);
                    let _ = individuals[idx]
                        .biology
                        .adjust_energy(consumed * ENERGY_RESTORED_PER_UNIT_FOOD);
                }
            }
            apply_metabolic_consequences(&mut individuals[idx].biology, &metabolic_config);
            if individuals[idx].biology.is_alive() {
                let _ = individuals[idx]
                    .biology
                    .advance_age(1.0, lifespan_range.max_ticks);
            }
            let after = individuals[idx].biology;

            let delta = BiologicalDelta::between(&before, &after);
            let reward = calculate_reward(&delta, &RewardWeights::default());

            if let Some((signature, intensity)) = perceived_this_tick {
                observe_signal_outcome(
                    &mut individuals[idx].memory,
                    &PerceivedSignal {
                        signal_id: FOOD_SIGNAL,
                        acoustic_signature: signature,
                        perceived_intensity: intensity,
                        distance: 0.0,
                    },
                    reward as f32,
                    tick,
                );
            }

            if after.is_alive() {
                individuals[idx].pending = Some(Pending {
                    observation,
                    action,
                    reward,
                });
            } else {
                individuals[idx].brain.learn(&Experience {
                    observation,
                    action,
                    reward,
                    next_observation: observation,
                    next_action: None,
                    terminal: true,
                });
                individuals[idx].pending = None;
            }

            if ate {
                if let Some(signal) = VocalSignal::vocalise(
                    &repertoire,
                    FOOD_SIGNAL,
                    region_id,
                    individuals[idx].position,
                    1.0,
                    5,
                ) {
                    next_incoming.push(BufferedSignal {
                        signal,
                        producer_index: idx,
                    });
                }
            }
        }
        incoming = next_incoming;

        // Reproduction: same shape as `lib.rs`'s B5.3 wiring, single
        // region, no migration. Capped at a carrying capacity — with
        // this experiment's deliberately short gestation (fast
        // generational turnover), unconstrained reproduction grows the
        // population geometrically far faster than old-age/starvation
        // deaths can cull it, which is a real resource-exhaustion bug
        // (observed: one run reached ~9GB RSS and was killed), not a
        // biologically meaningful outcome this experiment is trying to
        // measure. A carrying cap is a standard, honest population-
        // ecology control, not a cheat — it stands in for predation/
        // space pressure this single-region, no-predator experiment
        // doesn't otherwise model.
        let living_count = individuals.iter().filter(|i| i.biology.is_alive()).count();
        let eligible_females: Vec<usize> = if living_count >= CARRYING_CAPACITY {
            Vec::new()
        } else {
            individuals
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    i.biology.sex() == Sex::Female
                        && i.biology.is_alive()
                        && !i.biology.is_pregnant()
                })
                .map(|(idx, _)| idx)
                .collect()
        };
        for female_idx in eligible_females {
            let father_idx = individuals.iter().enumerate().position(|(idx, i)| {
                idx != female_idx
                    && i.biology.sex() == Sex::Male
                    && i.biology.is_alive()
                    && can_conceive(
                        individuals[female_idx].biology.is_alive(),
                        individuals[female_idx].biology.is_pregnant(),
                        individuals[female_idx].traits.fertility,
                        i.biology.is_alive(),
                        i.traits.fertility,
                        &fertility_config,
                    )
                    .is_ok()
            });
            if let Some(father_idx) = father_idx {
                let mother_id = individuals[female_idx].id;
                let father_id = individuals[father_idx].id;
                individuals[female_idx].biology.set_pregnant(true).ok();
                individuals[female_idx].pregnancy = Some(Pregnancy {
                    mother: mother_id,
                    father: father_id,
                    conceived_tick: tick,
                });
            }
        }

        let mut new_births: Vec<(IndividualId, BiologicalState, Traits, u32, IndividualId)> =
            Vec::new();
        for ind in &individuals {
            let Some(pregnancy) = &ind.pregnancy else {
                continue;
            };
            if !ind.biology.is_alive() {
                continue;
            }
            if !pregnancy.is_ready_to_give_birth(tick, &fertility_config) {
                continue;
            }
            let Some(father) = individuals.iter().find(|i| i.id == pregnancy.father) else {
                continue;
            };
            let child_id = IndividualId::new(next_individual_id);
            next_individual_id += 1;
            let mut birth_seed = seed ^ child_id.value();
            let newborn = give_birth(
                pregnancy,
                tick,
                &ind.traits,
                &father.traits,
                child_id,
                region_id,
                ind.generation.max(father.generation) + 1,
                &mutation_config,
                &lifespan_range,
                splitmix64(&mut birth_seed),
                &fertility_config,
            )
            .expect("gestation readiness was just checked above");
            new_births.push((
                ind.id,
                newborn.biology,
                newborn.traits,
                newborn.genealogy.generation,
                newborn.id,
            ));
        }
        for (mother_id, ..) in &new_births {
            if let Some(mother) = individuals.iter_mut().find(|i| i.id == *mother_id) {
                mother.pregnancy = None;
                mother.biology.set_pregnant(false).ok();
            }
        }
        for (_mother_id, biology_state, traits, generation, child_id) in new_births {
            individuals.push(Individual {
                id: child_id,
                position: start,
                traits,
                biology: biology_state,
                brain: brain_tabular::TabularBrain::with_defaults(
                    seed ^ child_id.value().wrapping_mul(0x9E3779B97F4A7C15),
                ),
                // Fresh, empty memory — never inherited. If this
                // newborn ever carries the association, it must have
                // formed it itself, by observing the real environment.
                memory: AssociativeMemory::new(AssociativeMemoryConfig::default()),
                pending: None,
                pregnancy: None,
                generation,
            });
        }

        if all_founders_dead_at.is_none()
            && individuals
                .iter()
                .filter(|i| i.generation == 0)
                .all(|i| !i.biology.is_alive())
        {
            all_founders_dead_at = Some(tick);
        }

        if tick % SNAPSHOT_INTERVAL == 0 {
            let alive: Vec<&Individual> = individuals
                .iter()
                .filter(|i| i.biology.is_alive())
                .collect();
            let signature = repertoire
                .signature_for(FOOD_SIGNAL)
                .expect("FOOD_SIGNAL id is within the default repertoire size");
            let with_association = alive
                .iter()
                .filter(|i| {
                    i.memory
                        .predict(&signature)
                        .is_some_and(|p| p > POSITIVE_PREDICTION_THRESHOLD)
                })
                .count() as u32;
            snapshots.push(Snapshot {
                tick,
                population: alive.len() as u32,
                with_association,
                min_generation_alive: alive.iter().map(|i| i.generation).min(),
                max_generation_alive: alive.iter().map(|i| i.generation).max(),
            });
        }
    }

    CultureRunMetrics {
        snapshots,
        all_founders_dead_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_completes_without_panicking() {
        let metrics = run_culture_experiment(42, 300, 10);
        assert!(!metrics.snapshots.is_empty());
    }

    #[test]
    fn population_never_exceeds_the_carrying_capacity() {
        // Negative test for the real resource-exhaustion bug found
        // while running this experiment the first time (population
        // grew unbounded, ~9GB RSS, had to be killed). Run long enough
        // for several generations' worth of reproduction attempts.
        let metrics = run_culture_experiment(7, 4_000, DEFAULT_POPULATION);
        // Allow modest overshoot: the cap only blocks *new* conceptions,
        // not births from pregnancies already in flight when the cap
        // was reached (up to `gestation_ticks` of already-conceived
        // pregnancies can still complete) — bounded lag, not unbounded
        // growth. 2x leaves headroom for that without masking a real
        // regression back to geometric explosion.
        let overshoot_limit = CARRYING_CAPACITY * 2;
        for s in &metrics.snapshots {
            assert!(
                (s.population as usize) <= overshoot_limit,
                "population {} exceeded the overshoot-tolerant limit {overshoot_limit} \
                 (cap {CARRYING_CAPACITY}) at tick {} — this looks like unbounded growth again, \
                 not bounded conception-to-birth lag",
                s.population,
                s.tick
            );
        }
    }

    #[test]
    fn final_prevalence_is_none_for_an_extinct_population() {
        let metrics = CultureRunMetrics {
            snapshots: vec![Snapshot {
                tick: 100,
                population: 0,
                with_association: 0,
                min_generation_alive: None,
                max_generation_alive: None,
            }],
            all_founders_dead_at: Some(50),
        };
        assert_eq!(metrics.final_prevalence(), None);
    }

    #[test]
    fn post_founder_prevalence_is_none_if_founders_never_died_out() {
        let metrics = CultureRunMetrics {
            snapshots: vec![Snapshot {
                tick: 100,
                population: 5,
                with_association: 5,
                min_generation_alive: Some(0),
                max_generation_alive: Some(0),
            }],
            all_founders_dead_at: None,
        };
        assert_eq!(metrics.post_founder_prevalence(), None);
    }

    #[test]
    fn post_founder_prevalence_matches_hand_calculation_when_defined() {
        let metrics = CultureRunMetrics {
            snapshots: vec![
                Snapshot {
                    tick: 50,
                    population: 10,
                    with_association: 10,
                    min_generation_alive: Some(0),
                    max_generation_alive: Some(0),
                },
                Snapshot {
                    tick: 150,
                    population: 4,
                    with_association: 2,
                    min_generation_alive: Some(1),
                    max_generation_alive: Some(2),
                },
                Snapshot {
                    tick: 250,
                    population: 4,
                    with_association: 4,
                    min_generation_alive: Some(2),
                    max_generation_alive: Some(3),
                },
            ],
            all_founders_dead_at: Some(100),
        };
        // Only the tick=150 and tick=250 snapshots are > 100: (0.5 + 1.0) / 2 = 0.75
        assert!((metrics.post_founder_prevalence().unwrap() - 0.75).abs() < 1e-9);
    }
}
