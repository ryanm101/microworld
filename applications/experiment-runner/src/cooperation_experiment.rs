//! Acceptance criterion "Cooperation": do individuals discover mutually
//! beneficial interactions? Per this project's hard rule, reward is
//! never given for "cooperation" as a labeled behaviour — only for real
//! biological state deltas. So this experiment can only ever measure an
//! *emergent* effect of two already-existing primitives interacting:
//!
//! - `Grasp` while standing on a real `ecology::ForagingGrid` food patch
//!   now gathers food into `carried_resources` instead of eating it
//!   immediately (this experiment is the first caller to give `Grasp`
//!   any real consequence at all — previously it was legality-checked
//!   but otherwise a no-op everywhere).
//! - `Ingest` now prefers eating from one's own `carried_resources` (if
//!   any) before falling back to a ground patch.
//! - `Release` while adjacent to another living individual transfers
//!   carried resources to them via the real `social::transfer_resources`
//!   (conservation-checked, never fabricates resources) — but only in
//!   the `CooperationEnabled` condition. In `CooperationDisabled`,
//!   `Release` has no special consequence (the pre-existing baseline
//!   behaviour every other tick loop in this project already has).
//!
//! The falsifiable claim: if cooperation is genuinely mutually
//! beneficial, a population where it's *possible* should show a
//! measurably different outcome (survival rate) than an otherwise
//! identical population where the exact same `Release`-while-adjacent
//! action pattern is inert. A null result here is a valid, honestly
//! reportable outcome — see `docs/experiments/cooperation.md`.
//!
//! Deliberately scoped like `communication_experiment.rs`: one region,
//! fixed population, no migration/reproduction, real `geography`/
//! `ecology`/`biology`/`senses`/`motor`/`brain-tabular`/`social`
//! throughout.

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders, BiologicalDelta,
    MetabolicConfig, RewardWeights,
};
use brain_api::{Brain, Experience};
use ecology::{ForagingConfig, ForagingGrid};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::RegionId;
use motor::{evaluate_action, ActionError, ActionIntent, ActionKind, LocalPosition};
use senses::Observation;
use social::transfer_resources;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooperationCondition {
    /// `Release` while adjacent to a living individual transfers
    /// carried resources to them for real.
    Enabled,
    /// `Release` has no special consequence — the baseline every other
    /// experiment in this project already has.
    Disabled,
}

impl CooperationCondition {
    pub fn label(&self) -> &'static str {
        match self {
            CooperationCondition::Enabled => "enabled",
            CooperationCondition::Disabled => "disabled",
        }
    }
}

pub const DEFAULT_POPULATION: u32 = 16;
pub const DEFAULT_TICKS: u32 = 1_000;
const FOOD_SENSING_RANGE: u32 = 12;
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
/// How much food one `Grasp` gathers into `carried_resources`, drawn
/// from the real patch at the individual's current tile.
const GRASP_AMOUNT: f32 = 0.3;
/// How much carried food one `Ingest`-from-inventory or `Release`
/// transfer moves at a time.
const TRANSFER_AMOUNT: f32 = 0.3;
/// Chebyshev distance at or below which two individuals are "adjacent"
/// for the purposes of a `Release` transfer.
const ADJACENCY_RANGE: u32 = 1;

#[derive(Debug, Clone, Copy, Default)]
pub struct CooperationRunMetrics {
    pub initial_population: u32,
    pub final_population: u32,
    pub deaths: u32,
    pub grasp_events: u64,
    pub transfer_events: u64,
    pub transfer_total_amount: f64,
}

impl CooperationRunMetrics {
    pub fn survival_rate(&self) -> f64 {
        self.final_population as f64 / self.initial_population as f64
    }
}

struct Individual {
    position: LocalPosition,
    biology: biology::BiologicalState,
    brain: brain_tabular::TabularBrain,
    pending: Option<Pending>,
}

struct Pending {
    observation: Observation,
    action: ActionIntent,
    reward: f32,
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

fn chebyshev_distance(a: LocalPosition, b: LocalPosition) -> u32 {
    a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Each individual starts at an independently-scattered passable tile
/// rather than all stacked on the single corner `first_passable_tile`
/// returns. Stacking everyone on one fixed tile made this experiment's
/// outcome depend entirely on whether that one corner happened to be
/// near a food patch for a given seed (confirmed empirically: most
/// seeds produced zero `Grasp` events at all under the single-start
/// design) — scattering is both more realistic (founders don't start
/// in a single pile) and removes that single-point-of-luck dependency.
fn scattered_start_position(map: &RegionMap, seed: u64, index: u32) -> LocalPosition {
    let mut state = seed ^ (index as u64).wrapping_mul(0xA24B_AED4_963E_E407);
    for _ in 0..64 {
        let x = (splitmix64(&mut state) % REGION_SIZE as u64) as u32;
        let y = (splitmix64(&mut state) % REGION_SIZE as u64) as u32;
        let candidate = LocalPosition { x, y };
        if evaluate_action(
            ActionIntent {
                kind: ActionKind::NoOp,
            },
            true,
            candidate,
            map,
        )
        .is_ok()
        {
            return candidate;
        }
    }
    first_passable_tile(map)
}

fn build_observation(
    biology: &biology::BiologicalState,
    forage_signal: Option<ecology::ForageSignal>,
    nearest_other_direction: Option<(f32, f32, f32)>,
) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    internal[4] = biology.carried_resources().min(1.0);
    let mut visual = [0.0; senses::VISUAL_LEN];
    let mut smell = [0.0; senses::SMELL_LEN];
    if let Some(signal) = forage_signal {
        visual[0] = signal.direction_x;
        visual[1] = signal.direction_y;
        visual[2] = signal.distance_fraction;
        visual[3] = signal.abundance_fraction;
        smell[0] = signal.direction_x;
        smell[1] = signal.direction_y;
    }
    // Perceivable (direction/distance only, never an identity or
    // carried-resource readout of the other individual) signal of the
    // nearest other living individual, so a brain has something to
    // condition "move toward/away from a neighbour" on — same
    // non-semantic discipline as food/signal perception elsewhere in
    // this project.
    if let Some((dx, dy, dist)) = nearest_other_direction {
        visual[4] = dx;
        visual[5] = dy;
        visual[6] = dist;
    }
    Observation::new(
        internal,
        visual,
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
        smell,
    )
}

/// Runs one (seed, condition) cooperation experiment and measures
/// outcomes. All individuals use `TabularBrain` — the comparison here
/// is between conditions (cooperation mechanically possible or not),
/// not between brain architectures.
#[allow(clippy::too_many_lines)]
pub fn run_cooperation_experiment(
    seed: u64,
    condition: CooperationCondition,
    ticks: u32,
    population: u32,
) -> CooperationRunMetrics {
    let region_id = RegionId::new(0);
    let map = generate_region(seed, region_id);
    let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
    let metabolic_config = MetabolicConfig::default();

    let mut individuals: Vec<Individual> = generate_founders(seed, region_id, population)
        .into_iter()
        .enumerate()
        .map(|(index, founder)| Individual {
            position: scattered_start_position(&map, seed, index as u32),
            biology: founder.biology,
            brain: brain_tabular::TabularBrain::with_defaults(
                seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15),
            ),
            pending: None,
        })
        .collect();

    let mut metrics = CooperationRunMetrics {
        initial_population: population,
        final_population: population,
        deaths: 0,
        grasp_events: 0,
        transfer_events: 0,
        transfer_total_amount: 0.0,
    };

    for _tick in 0..ticks as u64 {
        food.regenerate_all();
        let positions: Vec<LocalPosition> = individuals.iter().map(|i| i.position).collect();

        for idx in 0..individuals.len() {
            if !individuals[idx].biology.is_alive() {
                continue;
            }

            let nearest_other = positions
                .iter()
                .enumerate()
                .filter(|(other_idx, _)| {
                    *other_idx != idx && individuals[*other_idx].biology.is_alive()
                })
                .map(|(_, pos)| {
                    let dist = chebyshev_distance(positions[idx], *pos);
                    let dx = (pos.x as f32 - positions[idx].x as f32).clamp(-1.0, 1.0);
                    let dy = (pos.y as f32 - positions[idx].y as f32).clamp(-1.0, 1.0);
                    (dx, dy, dist)
                })
                .min_by_key(|(_, _, dist)| *dist);

            let forage_signal = food.nearest_within(
                individuals[idx].position.x,
                individuals[idx].position.y,
                FOOD_SENSING_RANGE,
            );
            let observation = build_observation(
                &individuals[idx].biology,
                forage_signal,
                nearest_other.map(|(dx, dy, dist)| (dx, dy, dist as f32 / (REGION_SIZE as f32))),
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

            match action.kind {
                ActionKind::Grasp => {
                    let gathered = food.consume_at(
                        individuals[idx].position.x,
                        individuals[idx].position.y,
                        GRASP_AMOUNT,
                    );
                    if gathered > 0.0 {
                        let _ = individuals[idx].biology.adjust_carried_resources(gathered);
                        metrics.grasp_events += 1;
                    }
                }
                ActionKind::Ingest => {
                    if individuals[idx].biology.carried_resources() > 0.0 {
                        let eaten =
                            TRANSFER_AMOUNT.min(individuals[idx].biology.carried_resources());
                        let _ = individuals[idx].biology.adjust_carried_resources(-eaten);
                        let _ = individuals[idx].biology.adjust_hunger(-eaten);
                        let _ = individuals[idx]
                            .biology
                            .adjust_energy(eaten * ENERGY_RESTORED_PER_UNIT_FOOD);
                    } else {
                        let consumed = food.consume_at(
                            individuals[idx].position.x,
                            individuals[idx].position.y,
                            TRANSFER_AMOUNT,
                        );
                        if consumed > 0.0 {
                            let _ = individuals[idx].biology.adjust_hunger(-consumed);
                            let _ = individuals[idx]
                                .biology
                                .adjust_energy(consumed * ENERGY_RESTORED_PER_UNIT_FOOD);
                        }
                    }
                }
                ActionKind::Release
                    if condition == CooperationCondition::Enabled
                        && individuals[idx].biology.carried_resources() > 0.0 =>
                {
                    if let Some(target_idx) = positions
                        .iter()
                        .enumerate()
                        .filter(|(other_idx, _)| {
                            *other_idx != idx
                                && individuals[*other_idx].biology.is_alive()
                                && chebyshev_distance(
                                    positions[idx],
                                    *positions.get(*other_idx).unwrap(),
                                ) <= ADJACENCY_RANGE
                        })
                        .map(|(other_idx, _)| other_idx)
                        .next()
                    {
                        let amount =
                            TRANSFER_AMOUNT.min(individuals[idx].biology.carried_resources());
                        // `transfer_resources` needs two simultaneous `&mut
                        // BiologicalState` from the same `Vec` — split the
                        // slice at whichever index is larger so each half
                        // owns exactly one of the two individuals.
                        let (giver, receiver) = if idx < target_idx {
                            let (a, b) = individuals.split_at_mut(target_idx);
                            (&mut a[idx].biology, &mut b[0].biology)
                        } else {
                            let (a, b) = individuals.split_at_mut(idx);
                            (&mut b[0].biology, &mut a[target_idx].biology)
                        };
                        if let Ok(actual) = transfer_resources(giver, receiver, amount) {
                            if actual > 0.0 {
                                metrics.transfer_events += 1;
                                metrics.transfer_total_amount += actual as f64;
                            }
                        }
                    }
                }
                _ => {}
            }

            apply_metabolic_consequences(&mut individuals[idx].biology, &metabolic_config);
            if individuals[idx].biology.is_alive() {
                let _ = individuals[idx].biology.advance_age(1.0, 50_000.0);
            }
            let after = individuals[idx].biology;

            let delta = BiologicalDelta::between(&before, &after);
            let reward = calculate_reward(&delta, &RewardWeights::default());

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
        }
    }

    let alive = individuals.iter().filter(|i| i.biology.is_alive()).count() as u32;
    metrics.final_population = alive;
    metrics.deaths = population - alive;
    metrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_in_each_condition_completes_without_panicking() {
        for condition in [
            CooperationCondition::Enabled,
            CooperationCondition::Disabled,
        ] {
            let metrics = run_cooperation_experiment(42, condition, 50, 8);
            assert!(metrics.final_population <= metrics.initial_population);
        }
    }

    #[test]
    fn disabled_condition_never_records_a_transfer_event() {
        // Negative test: even if two individuals end up adjacent with
        // carried resources and choose Release, the Disabled condition
        // must never register a transfer — the mechanism must be truly
        // inert, not just rare.
        let metrics = run_cooperation_experiment(7, CooperationCondition::Disabled, 2_000, 16);
        assert_eq!(metrics.transfer_events, 0);
        assert_eq!(metrics.transfer_total_amount, 0.0);
    }

    #[test]
    fn transfer_never_exceeds_what_the_giver_actually_carried_conservation_holds() {
        // Run enabled condition and sanity-check the resource-conservation
        // invariant transfer_resources itself guarantees: total transferred
        // can never exceed total gathered (grasp_events * GRASP_AMOUNT is
        // an upper bound on how much was ever available to move at all).
        let metrics = run_cooperation_experiment(99, CooperationCondition::Enabled, 2_000, 16);
        let max_possible_gathered = metrics.grasp_events as f64 * GRASP_AMOUNT as f64;
        assert!(
            metrics.transfer_total_amount <= max_possible_gathered + 1e-6,
            "transferred {} exceeds max possible gathered {}",
            metrics.transfer_total_amount,
            max_possible_gathered
        );
    }

    #[test]
    fn survival_rate_is_a_valid_fraction() {
        let metrics = run_cooperation_experiment(5, CooperationCondition::Enabled, 200, 10);
        let rate = metrics.survival_rate();
        assert!((0.0..=1.0).contains(&rate), "{rate} out of range");
    }
}
