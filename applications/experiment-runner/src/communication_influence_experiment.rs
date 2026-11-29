//! Communication-influence experiment: a stronger, narrower claim than
//! `communication_experiment.rs`'s C4 result. C4 proved a listener can
//! learn a sound->outcome *prediction* (association strength). This
//! experiment asks a different question: does perceiving a signal
//! (versus perceiving nothing) actually change what a listener *does
//! next* — the master acceptance criterion "signals measurably
//! influence other individuals" — and is that effect attributable to
//! the signal's real structure, not just to any auditory input at all.
//!
//! Method: for every tick in which an individual is alive, record
//! whether it perceived a signal this tick, and whether its chosen
//! action was `Ingest`. From that, compute
//! `P(Ingest | perceived a signal)` and `P(Ingest | perceived nothing)`
//! for the same population, under both the real repertoire ("on") and
//! a freshly-randomized-every-time signature ("randomized") condition.
//! The quantity of interest is the *difference* between those two
//! conditional probabilities within each condition — if structured
//! signals carry real influence, "on" should show a larger gap than
//! "randomized". A null result (no gap in either condition, or an
//! equal gap in both) is a valid, honestly-reportable outcome.

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders, BiologicalDelta,
    MetabolicConfig, RewardWeights,
};
use brain_api::{Brain, Experience};
use communication::{
    observe_signal_outcome, perceive, PerceivedSignal, PropagationConfig, SignalId,
    SignalRepertoire, VocalSignal, SIGNATURE_DIM,
};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::RegionId;
use memory::{AssociativeMemory, AssociativeMemoryConfig};
use motor::{evaluate_action, ActionError, ActionIntent, ActionKind, LocalPosition};
use senses::Observation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalCondition {
    On,
    Randomized,
}

impl SignalCondition {
    pub fn label(&self) -> &'static str {
        match self {
            SignalCondition::On => "on",
            SignalCondition::Randomized => "randomized",
        }
    }
}

pub const DEFAULT_POPULATION: u32 = 20;
pub const DEFAULT_TICKS: u32 = 2_000;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
const FOOD_SENSING_RANGE: u32 = 12;
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
const FOOD_SIGNAL: SignalId = SignalId(3);

#[derive(Debug, Clone, Copy, Default)]
pub struct InfluenceMetrics {
    pub ingest_given_signal: u64,
    pub ticks_with_signal: u64,
    pub ingest_given_no_signal: u64,
    pub ticks_without_signal: u64,
}

impl InfluenceMetrics {
    fn merge(&mut self, other: &InfluenceMetrics) {
        self.ingest_given_signal += other.ingest_given_signal;
        self.ticks_with_signal += other.ticks_with_signal;
        self.ingest_given_no_signal += other.ingest_given_no_signal;
        self.ticks_without_signal += other.ticks_without_signal;
    }

    /// `None` if genuinely unmeasurable (zero ticks in that bucket),
    /// never silently defaulted to 0.0 — this project's established
    /// convention for undefined ratios.
    pub fn p_ingest_given_signal(&self) -> Option<f64> {
        if self.ticks_with_signal == 0 {
            None
        } else {
            Some(self.ingest_given_signal as f64 / self.ticks_with_signal as f64)
        }
    }

    pub fn p_ingest_given_no_signal(&self) -> Option<f64> {
        if self.ticks_without_signal == 0 {
            None
        } else {
            Some(self.ingest_given_no_signal as f64 / self.ticks_without_signal as f64)
        }
    }

    /// The influence differential: how much more (or less) likely
    /// `Ingest` is immediately after perceiving a signal than with no
    /// signal at all. `None` if either side is unmeasurable.
    pub fn influence_differential(&self) -> Option<f64> {
        Some(self.p_ingest_given_signal()? - self.p_ingest_given_no_signal()?)
    }
}

struct Individual {
    position: LocalPosition,
    biology: biology::BiologicalState,
    brain: brain_tabular::TabularBrain,
    memory: AssociativeMemory,
    pending: Option<Pending>,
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

fn random_signature(rng_state: &mut u64) -> [f32; SIGNATURE_DIM] {
    let mut out = [0.0_f32; SIGNATURE_DIM];
    for slot in &mut out {
        let bits = (splitmix64(rng_state) >> 40) as f32 / (1u32 << 24) as f32;
        *slot = bits * 1.1;
    }
    out
}

fn build_observation(
    biology: &biology::BiologicalState,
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

/// Runs one (seed, condition) influence experiment.
#[allow(clippy::too_many_lines)]
pub fn run_influence_experiment(
    seed: u64,
    condition: SignalCondition,
    ticks: u32,
    population: u32,
) -> InfluenceMetrics {
    let region_id = RegionId::new(0);
    let map = generate_region(seed, region_id);
    let start = first_passable_tile(&map);
    let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
    let metabolic_config = MetabolicConfig::default();
    let propagation_config = PropagationConfig::default();
    let repertoire = SignalRepertoire::default_size();
    let mut rng_state = seed ^ 0xC0FF_EE00_D15E_BA5E_u64.rotate_left(1);

    let mut individuals: Vec<Individual> = generate_founders(seed, region_id, population)
        .into_iter()
        .map(|founder| Individual {
            position: start,
            biology: founder.biology,
            brain: brain_tabular::TabularBrain::with_defaults(
                seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15),
            ),
            memory: AssociativeMemory::new(AssociativeMemoryConfig::default()),
            pending: None,
        })
        .collect();

    let mut incoming: Vec<BufferedSignal> = Vec::new();
    let mut metrics = InfluenceMetrics::default();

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
                    let signature = match condition {
                        SignalCondition::On => perceived.acoustic_signature,
                        SignalCondition::Randomized => random_signature(&mut rng_state),
                    };
                    perceived_this_tick = Some((signature, perceived.perceived_intensity));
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

            let chose_ingest = action.kind == ActionKind::Ingest;
            if perceived_this_tick.is_some() {
                metrics.ticks_with_signal += 1;
                if chose_ingest {
                    metrics.ingest_given_signal += 1;
                }
            } else {
                metrics.ticks_without_signal += 1;
                if chose_ingest {
                    metrics.ingest_given_no_signal += 1;
                }
            }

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
            if chose_ingest {
                let consumed = food.consume_at(
                    individuals[idx].position.x,
                    individuals[idx].position.y,
                    0.3,
                );
                if consumed > 0.0 {
                    let _ = individuals[idx].biology.adjust_hunger(-consumed);
                    let _ = individuals[idx]
                        .biology
                        .adjust_energy(consumed * ENERGY_RESTORED_PER_UNIT_FOOD);
                }
            }
            apply_metabolic_consequences(&mut individuals[idx].biology, &metabolic_config);
            if individuals[idx].biology.is_alive() {
                let _ = individuals[idx].biology.advance_age(1.0, 50_000.0);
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

            if let ActionKind::Vocalise(repertoire_index) = action.kind {
                if let Some(signal) = VocalSignal::vocalise(
                    &repertoire,
                    SignalId(repertoire_index),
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
    }

    metrics
}

pub fn collect_influence_samples(condition: SignalCondition, seeds: &[u64]) -> InfluenceMetrics {
    let mut total = InfluenceMetrics::default();
    for &seed in seeds {
        let m = run_influence_experiment(seed, condition, DEFAULT_TICKS, DEFAULT_POPULATION);
        total.merge(&m);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_in_each_condition_completes_without_panicking() {
        for condition in [SignalCondition::On, SignalCondition::Randomized] {
            let metrics = run_influence_experiment(42, condition, 50, 10);
            let _ = metrics.influence_differential();
        }
    }

    #[test]
    fn differential_is_none_when_either_bucket_is_unmeasurable() {
        let metrics = InfluenceMetrics {
            ingest_given_signal: 3,
            ticks_with_signal: 5,
            ingest_given_no_signal: 0,
            ticks_without_signal: 0,
        };
        assert_eq!(metrics.p_ingest_given_no_signal(), None);
        assert_eq!(metrics.influence_differential(), None);
    }

    #[test]
    fn differential_matches_hand_calculation_when_defined() {
        let metrics = InfluenceMetrics {
            ingest_given_signal: 6,
            ticks_with_signal: 10,
            ingest_given_no_signal: 2,
            ticks_without_signal: 10,
        };
        // 0.6 - 0.2 = 0.4
        assert!((metrics.influence_differential().unwrap() - 0.4).abs() < 1e-9);
    }

    #[test]
    fn merge_sums_both_buckets_independently() {
        let mut a = InfluenceMetrics {
            ingest_given_signal: 1,
            ticks_with_signal: 2,
            ingest_given_no_signal: 3,
            ticks_without_signal: 4,
        };
        let b = InfluenceMetrics {
            ingest_given_signal: 1,
            ticks_with_signal: 1,
            ingest_given_no_signal: 1,
            ticks_without_signal: 1,
        };
        a.merge(&b);
        assert_eq!(a.ingest_given_signal, 2);
        assert_eq!(a.ticks_with_signal, 3);
        assert_eq!(a.ingest_given_no_signal, 4);
        assert_eq!(a.ticks_without_signal, 5);
    }
}
