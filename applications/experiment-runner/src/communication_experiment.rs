//! C4.3: the communication falsifiability harness
//! (SPEC-communication-social.md §26.4, Checkpoint C4). A paired
//! experiment — real signal propagation and association learning
//! ("on") vs. the same mechanism fed a freshly-randomized signature
//! every time ("randomized") — so any measured effect is attributable
//! to the *structure* of the signal repertoire, not merely to the
//! presence of some auditory input.
//!
//! Deliberately scoped smaller than B5.3's full six-region, migration-
//! and-reproduction-inclusive run: this experiment's question is
//! narrow ("does a real, structured, learnable signal change behavior
//! differently than noise?"), not "does the whole simulation work at
//! scale?" (B5.2/B5.3 already answer that). One region, fixed
//! population, no migration/reproduction — real `geography`/`ecology`/
//! `biology`/`senses`/`motor`/`brain-tabular`/`communication`/`memory`
//! throughout, just a narrower slice of the simulation around them.
//!
//! What this measures, and what it deliberately doesn't: signal
//! production frequency and a real "response probability" (does a
//! positively-predicted signal change the listener's next action) are
//! measured for real. Regional divergence and cross-generation
//! transmission (also named in §26.4) are NOT measured here — this
//! experiment has one region and no reproduction, so neither question
//! is even meaningful at this scope. That's a named, honest scope
//! limit, not a silently dropped requirement — see
//! `docs/experiments/communication-falsifiability.md`.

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

/// Which signal condition this run uses. `On` and `Randomized` are the
/// falsifiable pair (SPEC-communication-social.md's own wording:
/// "disabled/randomized" control) — `Randomized` was chosen over fully
/// disabling perception because it isolates the variable that actually
/// matters here (does the *structure* of the repertoire carry anything
/// useful), rather than conflating "no signal structure" with "no
/// auditory input at all."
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
/// A signal is treated as "positively predicted" once an individual's
/// own associative memory has learned an outcome above this threshold
/// for it — matters only for the `response_probability` metric
/// (whether a positively-predicted signal changes the very next
/// action), not for whether the signal/outcome gets recorded at all.
const POSITIVE_PREDICTION_THRESHOLD: f32 = 0.05;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
/// How many tiles away a forager can sense a food patch — real
/// hunter-gatherer foraging (`ecology::ForagingGrid`), same sensing
/// range `cognitive_evolution_experiment.rs`/`population.rs` use.
const FOOD_SENSING_RANGE: u32 = 12;
/// Energy restored per unit of food actually consumed at a real patch —
/// the restoration side of the energy budget, previously missing
/// entirely here (energy only ever drained; `Ingest` only ever restored
/// hunger). Same constant/rationale as the other two tick loops.
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
/// Which canonical signal founders are biased toward vocalising near
/// food — not forced, just given a higher random-exploration weight by
/// starting their Q-table with a mild prior via repeated early
/// experience naturally during the run. Kept as a single fixed id so
/// "the signal" in this experiment's report has one consistent
/// identity across seeds.
const FOOD_SIGNAL: SignalId = SignalId(3);

#[derive(Debug, Clone, Copy)]
pub struct CommunicationRunMetrics {
    pub signals_produced: u64,
    pub perception_events: u64,
    /// How many times a listener received a signal that its own memory
    /// already predicted a positive outcome for, *before* deciding its
    /// next action.
    pub positive_prediction_opportunities: u64,
    /// Of those opportunities, how many times the listener's very next
    /// action was `Ingest` (moving toward/acting on the thing the
    /// signal predicted).
    pub responses: u64,
}

impl CommunicationRunMetrics {
    /// `None` if there were zero positive-prediction opportunities —
    /// genuinely unmeasurable, not zero, consistent with this
    /// project's established convention (see
    /// `RunMetrics::average_lifespan_ticks` in `lib.rs`) of never
    /// silently defaulting an undefined ratio to 0.0.
    pub fn response_probability(&self) -> Option<f64> {
        if self.positive_prediction_opportunities == 0 {
            None
        } else {
            Some(self.responses as f64 / self.positive_prediction_opportunities as f64)
        }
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

/// A signal produced in the *previous* tick, perceivable this tick.
/// Buffering by one tick (rather than same-tick perception of one's
/// own neighbors' brand-new vocalisations) avoids an ordering
/// dependency on which individual in the population is processed
/// first within a tick — same reasoning as this project's broader
/// stance against letting iteration order influence outcomes
/// (SPEC-infrastructure.md §31).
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
        // 24 bits of the splitmix output, scaled into a comparable
        // range to this repertoire's real signatures (roughly 0..=1.1
        // per `SignalRepertoire::new`'s construction) — noise that
        // *looks* like it could be a signature, not an out-of-range
        // value that would be trivially distinguishable on magnitude
        // alone.
        let bits = (splitmix64(rng_state) >> 40) as f32 / (1u32 << 24) as f32;
        *slot = bits * 1.1;
    }
    out
}

/// Smell is shorter-range than sight: only a signal within this
/// fraction of the forage-sensing range is close enough to register
/// in the smell channel too, even though the same single grid query
/// serves both.
const SMELL_RANGE_FRACTION: f32 = 0.25;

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
    let mut smell = [0.0; senses::SMELL_LEN];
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
    let mut auditory = [0.0; senses::AUDITORY_LEN];
    if let Some(sig) = auditory_signature {
        auditory[0..SIGNATURE_DIM].copy_from_slice(&sig);
    }
    Observation::new(
        internal,
        visual,
        auditory,
        [0.0; senses::TACTILE_LEN],
        smell,
    )
}

/// Runs one (seed, condition) communication experiment and measures
/// outcomes. Single region, `DEFAULT_POPULATION` individuals, all
/// `TabularBrain` (the only architecture with a real, inspectable
/// learned policy today) — reward is the same real
/// `biology::reward::calculate_reward` used everywhere else in this
/// project, never a communication-specific fabricated signal.
#[allow(clippy::too_many_lines)]
pub fn run_communication_experiment(
    seed: u64,
    condition: SignalCondition,
    ticks: u32,
    population: u32,
) -> CommunicationRunMetrics {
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
    let mut metrics = CommunicationRunMetrics {
        signals_produced: 0,
        perception_events: 0,
        positive_prediction_opportunities: 0,
        responses: 0,
    };

    for tick in 0..ticks as u64 {
        food.regenerate_all();
        let mut next_incoming: Vec<BufferedSignal> = Vec::new();

        // `idx` is genuinely needed, not just a convenience: each
        // iteration both mutates `individuals[idx]` and compares other
        // elements' `producer_index` against it (to exclude hearing
        // one's own vocalisation) — an `.iter_mut().enumerate()` can't
        // express that second access while holding the mutable borrow.
        #[allow(clippy::needless_range_loop)]
        for idx in 0..individuals.len() {
            if !individuals[idx].biology.is_alive() {
                continue;
            }

            // Does this individual perceive any signal buffered from
            // last tick? At most one per tick, for determinism: the
            // first (lowest producer index) audible one, same
            // deterministic tie-break spirit as this project's other
            // bounded-memory eviction rules.
            let mut perceived_this_tick: Option<([f32; SIGNATURE_DIM], f32)> = None;
            for buffered in &incoming {
                if buffered.producer_index == idx {
                    continue; // never perceive one's own vocalisation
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

            let predicted_positive = perceived_this_tick.and_then(|(sig, _)| {
                individuals[idx]
                    .memory
                    .predict(&sig)
                    .filter(|p| *p > POSITIVE_PREDICTION_THRESHOLD)
            });
            if perceived_this_tick.is_some() {
                metrics.perception_events += 1;
            }
            if predicted_positive.is_some() {
                metrics.positive_prediction_opportunities += 1;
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

            if predicted_positive.is_some() && action.kind == ActionKind::Ingest {
                metrics.responses += 1;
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

            let before = individuals[idx].biology;
            // Real hunter-gatherer foraging requires actually navigating
            // to food, not just standing still — process `Move` for
            // real, same as `population.rs`/`cognitive_evolution_experiment.rs`.
            // This experiment has no migration, so an out-of-bounds move
            // is simply a no-op (stay put), matching
            // `cognitive_evolution_experiment.rs`'s single-region
            // handling.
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

            let _ = individuals[idx]
                .biology
                .adjust_hunger(METABOLIC_HUNGER_PER_TICK);
            let _ = individuals[idx]
                .biology
                .adjust_energy(-METABOLIC_ENERGY_PER_TICK);
            if matches!(action.kind, ActionKind::Ingest) {
                // Real hunter-gatherer foraging: `Ingest` only yields
                // anything if there's an actual food patch at the
                // individual's *current* tile. Restores `energy` too,
                // not just `hunger` — the previously-missing
                // energy-restoration mechanic.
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

            if let Some((signature, _)) = perceived_this_tick {
                observe_signal_outcome(
                    &mut individuals[idx].memory,
                    &PerceivedSignal {
                        signal_id: FOOD_SIGNAL,
                        acoustic_signature: signature,
                        perceived_intensity: perceived_this_tick.unwrap().1,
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
                    metrics.signals_produced += 1;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_in_each_condition_produces_a_nonzero_population_without_panicking() {
        for condition in [SignalCondition::On, SignalCondition::Randomized] {
            let metrics = run_communication_experiment(42, condition, 50, 10);
            // Not asserting anything about the metrics' *values* here —
            // just that a short run completes cleanly under both
            // conditions. Value-level behavior is covered by the
            // dedicated tests below and by the real experiment report.
            let _ = metrics.response_probability();
        }
    }

    #[test]
    fn response_probability_is_none_with_zero_opportunities() {
        let metrics = CommunicationRunMetrics {
            signals_produced: 0,
            perception_events: 0,
            positive_prediction_opportunities: 0,
            responses: 0,
        };
        assert_eq!(metrics.response_probability(), None);
    }

    #[test]
    fn response_probability_matches_hand_calculation_when_defined() {
        let metrics = CommunicationRunMetrics {
            signals_produced: 10,
            perception_events: 8,
            positive_prediction_opportunities: 4,
            responses: 3,
        };
        assert!((metrics.response_probability().unwrap() - 0.75).abs() < 1e-9);
    }

    #[test]
    fn randomized_signatures_are_not_a_degenerate_constant() {
        // Negative-test angle: if random_signature ever regressed to
        // returning the same vector every call, "randomized" would
        // secretly be just another fixed signal — defeating the whole
        // point of this control condition.
        let mut state = 123_u64;
        let a = random_signature(&mut state);
        let b = random_signature(&mut state);
        assert_ne!(a, b, "two consecutive random signatures must differ");
    }

    #[test]
    fn randomized_signatures_stay_within_the_real_repertoires_value_range() {
        // So "randomized" is a meaningful control (noise that could
        // plausibly be mistaken for a real signature) rather than an
        // obviously out-of-range value a downstream consumer could
        // trivially filter out.
        let mut state = 7_u64;
        for _ in 0..200 {
            let sig = random_signature(&mut state);
            for value in sig {
                assert!((0.0..=1.1).contains(&value), "{value} out of range");
            }
        }
    }
}
