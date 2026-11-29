//! Acceptance criterion "Technology": are previously unknown useful
//! object interactions *discovered* by a learning agent, not merely
//! mechanically present? `materials::processing::effort_multiplier` /
//! `biology::processing::apply_processing_cost` already prove the
//! physical law ("a sharp tool reduces processing effort") exists and
//! is measurable — by direct test, not by a brain finding it. That is
//! a different, narrower claim than this one.
//!
//! This experiment places fixed `ToolPatch` locations (half sharp, half
//! dull) in a region. `Manipulate` while standing on a patch "picks up"
//! that tool (remembered as the individual's `current_tool` until they
//! `Manipulate` again — a loose stand-in for a real inventory/held-item
//! concept this project doesn't have yet, scoped to this experiment
//! only, documented as such). `Ingest` always eats real
//! `ecology::ForagingGrid` food as in every other experiment, but now
//! *also* pays a processing cost via `apply_processing_cost`, discounted
//! by `current_tool`'s sharpness if any — so holding a sharp tool before
//! eating yields a strictly better net energy outcome, through the same
//! real reward model every other experiment uses, never a labeled
//! "use_sharp_tool" bonus.
//!
//! The falsifiable claim: if a brain can discover this, its fraction of
//! sharp-patch `Manipulate` events (vs. dull) should measurably increase
//! from the early ticks to the late ticks of a run, while a
//! random-action control's fraction should stay flat near the
//! population base rate (patches are split roughly evenly). A null
//! result — no learned increase — is a valid, honestly reportable
//! outcome. See `docs/experiments/technology-discovery.md`.
//!
//! Deliberately scoped like `communication_experiment.rs`/
//! `cooperation_experiment.rs`: one region, fixed population, no
//! migration/reproduction, real `geography`/`ecology`/`biology`/
//! `senses`/`motor`/`materials` throughout; brain architecture (random
//! vs. tabular) is the compared variable here, not the condition.

use biology::{
    apply_metabolic_consequences, apply_processing_cost, calculate_reward, generate_founders,
    BiologicalDelta, MetabolicConfig, RewardWeights,
};
use brain_api::{Brain, Experience};
use ecology::{ForagingConfig, ForagingGrid};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::RegionId;
use materials::{MaterialProperties, ProcessingEffortConfig};
use motor::{evaluate_action, ActionError, ActionIntent, ActionKind, LocalPosition};
use senses::Observation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TechnologyBrainKind {
    Random,
    Tabular,
}

impl TechnologyBrainKind {
    pub fn label(&self) -> &'static str {
        match self {
            TechnologyBrainKind::Random => "random",
            TechnologyBrainKind::Tabular => "tabular-sarsa",
        }
    }
}

pub const DEFAULT_POPULATION: u32 = 16;
pub const DEFAULT_TICKS: u32 = 1_000;
const FOOD_SENSING_RANGE: u32 = 12;
const TOOL_SENSING_RANGE: u32 = 12;
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
/// Base energy cost `Ingest` pays before any tool discount — the thing
/// a sharp tool reduces.
const BASE_PROCESSING_COST: f32 = 0.02;
/// Number of fixed tool patches scattered through the region, split as
/// evenly as integer division allows between sharp and dull.
const TOOL_PATCH_COUNT: usize = 80;

fn sharp_tool() -> MaterialProperties {
    MaterialProperties::new(1.0, 0.5, 5.0, 0.9, 0.0, 6.0).expect("valid sharp-tool properties")
}

fn dull_tool() -> MaterialProperties {
    MaterialProperties::new(1.0, 0.5, 2.0, 0.05, 0.0, 6.0).expect("valid dull-tool properties")
}

#[derive(Debug, Clone, Copy)]
struct ToolPatch {
    x: u32,
    y: u32,
    sharp: bool,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic given `seed`. Patches are placed on any in-bounds
/// tile — legality of standing there is checked at use time, same as
/// every other placed-resource pattern in this project.
fn generate_tool_patches(seed: u64) -> Vec<ToolPatch> {
    let mut state = seed ^ 0x7001_7001_7001_7001;
    (0..TOOL_PATCH_COUNT)
        .map(|i| {
            let x = (splitmix64(&mut state) % REGION_SIZE as u64) as u32;
            let y = (splitmix64(&mut state) % REGION_SIZE as u64) as u32;
            ToolPatch {
                x,
                y,
                sharp: i % 2 == 0,
            }
        })
        .collect()
}

fn patch_at(patches: &[ToolPatch], x: u32, y: u32) -> Option<ToolPatch> {
    patches.iter().find(|p| p.x == x && p.y == y).copied()
}

fn nearest_patch_direction(
    patches: &[ToolPatch],
    x: u32,
    y: u32,
    range: u32,
) -> Option<(f32, f32, f32)> {
    patches
        .iter()
        .map(|p| {
            let dist = (p.x.abs_diff(x).pow(2) + p.y.abs_diff(y).pow(2)) as f32;
            (p, dist.sqrt())
        })
        .filter(|(_, dist)| *dist <= range as f32)
        .min_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap())
        .map(|(p, dist)| {
            let dx = (p.x as f32 - x as f32).clamp(-1.0, 1.0);
            let dy = (p.y as f32 - y as f32).clamp(-1.0, 1.0);
            (dx, dy, dist / range as f32)
        })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TechnologyRunMetrics {
    pub initial_population: u32,
    pub final_population: u32,
    /// (sharp_manipulate_count, dull_manipulate_count), split by
    /// whether the event happened in the first or second half of the
    /// run's ticks — the comparison this experiment actually tests.
    pub early_sharp: u64,
    pub early_dull: u64,
    pub late_sharp: u64,
    pub late_dull: u64,
}

impl TechnologyRunMetrics {
    pub fn survival_rate(&self) -> f64 {
        self.final_population as f64 / self.initial_population as f64
    }

    /// `None` if there were zero manipulate-on-patch events in that
    /// window — genuinely unmeasurable, not zero.
    pub fn early_sharp_fraction(&self) -> Option<f64> {
        let total = self.early_sharp + self.early_dull;
        if total == 0 {
            None
        } else {
            Some(self.early_sharp as f64 / total as f64)
        }
    }

    pub fn late_sharp_fraction(&self) -> Option<f64> {
        let total = self.late_sharp + self.late_dull;
        if total == 0 {
            None
        } else {
            Some(self.late_sharp as f64 / total as f64)
        }
    }
}

struct Individual {
    position: LocalPosition,
    biology: biology::BiologicalState,
    brain: Box<dyn Brain>,
    current_tool: Option<MaterialProperties>,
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

/// Each individual starts at an independently-scattered passable tile
/// rather than all stacked on the single corner `first_passable_tile`
/// returns. Stacking everyone on one fixed tile made this experiment's
/// outcome depend entirely on whether that one corner happened to be
/// near a food/tool patch for a given seed (confirmed empirically: most
/// seeds produced zero manipulate/ingest events at all under the
/// single-start design) — scattering is both more realistic and removes
/// that single-point-of-luck dependency. Same fix as
/// `cooperation_experiment.rs`.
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
    tool_direction: Option<(f32, f32, f32)>,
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
        smell[0] = signal.direction_x;
        smell[1] = signal.direction_y;
    }
    // Direction/distance only — never a semantic "this tool is sharp"
    // flag. The brain must learn the consequence of manipulating here
    // through reward, same non-semantic discipline as everywhere else.
    if let Some((dx, dy, dist)) = tool_direction {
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

#[allow(clippy::too_many_lines, clippy::needless_range_loop)]
pub fn run_technology_experiment(
    seed: u64,
    brain_kind: TechnologyBrainKind,
    ticks: u32,
    population: u32,
) -> TechnologyRunMetrics {
    let region_id = RegionId::new(0);
    let map = generate_region(seed, region_id);
    let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
    let patches = generate_tool_patches(seed);
    let metabolic_config = MetabolicConfig::default();
    let processing_config = ProcessingEffortConfig::default();

    let mut individuals: Vec<Individual> = generate_founders(seed, region_id, population)
        .into_iter()
        .enumerate()
        .map(|(index, founder)| {
            let brain_seed = seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15);
            let brain: Box<dyn Brain> = match brain_kind {
                TechnologyBrainKind::Random => Box::new(brain_random::RandomBrain::new(brain_seed)),
                TechnologyBrainKind::Tabular => {
                    Box::new(brain_tabular::TabularBrain::with_defaults(brain_seed))
                }
            };
            Individual {
                position: scattered_start_position(&map, seed, index as u32),
                biology: founder.biology,
                brain,
                current_tool: None,
                pending: None,
            }
        })
        .collect();

    let mut metrics = TechnologyRunMetrics {
        initial_population: population,
        final_population: population,
        early_sharp: 0,
        early_dull: 0,
        late_sharp: 0,
        late_dull: 0,
    };
    let half_tick = ticks as u64 / 2;

    for tick in 0..ticks as u64 {
        food.regenerate_all();

        for idx in 0..individuals.len() {
            if !individuals[idx].biology.is_alive() {
                continue;
            }

            let forage_signal = food.nearest_within(
                individuals[idx].position.x,
                individuals[idx].position.y,
                FOOD_SENSING_RANGE,
            );
            let tool_direction = nearest_patch_direction(
                &patches,
                individuals[idx].position.x,
                individuals[idx].position.y,
                TOOL_SENSING_RANGE,
            );
            let observation =
                build_observation(&individuals[idx].biology, forage_signal, tool_direction);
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

            if matches!(action.kind, ActionKind::Manipulate) {
                if let Some(patch) = patch_at(
                    &patches,
                    individuals[idx].position.x,
                    individuals[idx].position.y,
                ) {
                    individuals[idx].current_tool = Some(if patch.sharp {
                        sharp_tool()
                    } else {
                        dull_tool()
                    });
                    let (sharp_count, dull_count) = if tick < half_tick {
                        (&mut metrics.early_sharp, &mut metrics.early_dull)
                    } else {
                        (&mut metrics.late_sharp, &mut metrics.late_dull)
                    };
                    if patch.sharp {
                        *sharp_count += 1;
                    } else {
                        *dull_count += 1;
                    }
                }
            }

            if matches!(action.kind, ActionKind::Ingest) {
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
                    // The real discovery-worthy consequence: processing
                    // (preparing to eat) costs energy, discounted by
                    // whatever tool, if any, is currently held.
                    let tool = individuals[idx].current_tool;
                    let _ = apply_processing_cost(
                        &mut individuals[idx].biology,
                        BASE_PROCESSING_COST,
                        tool.as_ref(),
                        &processing_config,
                    );
                }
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
    metrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_run_in_each_brain_kind_completes_without_panicking() {
        for kind in [TechnologyBrainKind::Random, TechnologyBrainKind::Tabular] {
            let metrics = run_technology_experiment(42, kind, 100, 8);
            assert!(metrics.final_population <= metrics.initial_population);
        }
    }

    #[test]
    fn sharp_and_dull_fractions_are_none_with_zero_events() {
        let metrics = TechnologyRunMetrics::default();
        assert_eq!(metrics.early_sharp_fraction(), None);
        assert_eq!(metrics.late_sharp_fraction(), None);
    }

    #[test]
    fn fraction_matches_hand_calculation_when_defined() {
        let metrics = TechnologyRunMetrics {
            initial_population: 10,
            final_population: 10,
            early_sharp: 3,
            early_dull: 1,
            late_sharp: 0,
            late_dull: 0,
        };
        assert!((metrics.early_sharp_fraction().unwrap() - 0.75).abs() < 1e-9);
        assert_eq!(metrics.late_sharp_fraction(), None);
    }

    #[test]
    fn tool_patches_are_deterministic_given_a_seed() {
        let a = generate_tool_patches(123);
        let b = generate_tool_patches(123);
        assert_eq!(a.len(), b.len());
        for (p1, p2) in a.iter().zip(b.iter()) {
            assert_eq!(p1.x, p2.x);
            assert_eq!(p1.y, p2.y);
            assert_eq!(p1.sharp, p2.sharp);
        }
    }

    #[test]
    fn tool_patches_split_roughly_evenly_between_sharp_and_dull() {
        let patches = generate_tool_patches(7);
        let sharp = patches.iter().filter(|p| p.sharp).count();
        assert_eq!(sharp, TOOL_PATCH_COUNT / 2);
    }

    #[test]
    fn manipulating_off_a_patch_tile_has_no_effect_negative_case() {
        // Negative test: the very first tick's position (first_passable_tile)
        // is extremely unlikely to coincide with a generated tool patch —
        // confirm patch_at returns None there, i.e. Manipulate off-patch is
        // a genuine no-op, not silently always-sharp.
        let region_id = RegionId::new(0);
        let map = generate_region(999, region_id);
        let start = first_passable_tile(&map);
        let patches = generate_tool_patches(999);
        assert!(patch_at(&patches, start.x, start.y).is_none());
    }
}
