//! B5.3: the scientific comparison between a random-action control and
//! tabular SARSA. This crate is a *consumer* of the real simulation
//! crates (geography/ecology/biology/senses/motor/migration/
//! reproduction/genome/brain-*), the same ones `tests/integration`'s
//! B5.2 capstone proves work at scale — it runs the same kind of real
//! tick loop, just parameterized by seed and brain type, and measures
//! outcomes instead of asserting invariants.
//!
//! Split from `main.rs` specifically so the statistics (the one part
//! of this task with real, hand-verifiable logic) can be unit tested
//! directly, per this project's TDD standard.

pub mod cognitive_evolution_experiment;
pub mod communication_experiment;
pub mod communication_influence_experiment;
pub mod cooperation_experiment;
pub mod culture_experiment;
pub mod scarcity_experiment;
pub mod technology_experiment;

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders, BiologicalDelta,
    BiologicalState, LifespanRange, MetabolicConfig, RewardWeights, Sex, Traits,
};
use brain_api::{Brain, Experience};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid};
use genome::MutationConfig;
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::{IndividualId, RegionId};
use migration::{attempt_boundary_crossing, BoundaryConfig, WorldTopology};
use motor::{evaluate_action, ActionError, ActionKind, LocalPosition};
use reproduction::{can_conceive, give_birth, FertilityConfig, Pregnancy};
use senses::Observation;
use std::collections::HashMap;

/// Default population shape — matches `SPEC-survival-learning.md`'s
/// default (20 founders/region) and `tests/integration`'s B5.2 scale
/// (6 regions, same as the 6-container infrastructure layout).
pub const DEFAULT_REGION_COUNT: u64 = 6;
pub const DEFAULT_FOUNDERS_PER_REGION: u32 = 20;
/// Calibrated, not copied from B5.2's scale. Re-calibrated 2026-12-01
/// after `ecology::ForagingConfig::placement_probability`'s default
/// changed 0.08 -> 0.35 (the live deployed cluster was found to starve
/// every region to total extinction at 0.08 — see
/// `docs/mechanics/ecology.md`) and the gathering/hunting energy split
/// was wired in everywhere: both changes delay and soften the die-off
/// curve, so the *previous* value (1,400) went fully stale in the
/// other direction from the 2026-11-30 recalibration below — it now
/// produced a ~98%/~99% ceiling (both conditions nearly always
/// surviving) instead of a real comparison. A fresh sweep (see
/// `calibration_sweep_find_a_non_saturated_tick_window`, `#[ignore]`d —
/// re-run it by hand after any future change to the food economy or
/// the metabolic curve) found the same shape as before, just shifted
/// later and asymmetric: at 1,800 both conditions are still high
/// (random 81.3%, tabular 75.5%); by 2,200 random has collapsed toward
/// a floor (20.5%, heading to ~1% by 2,600) while tabular stays stable
/// (57.7%, barely moving by 2,600) — a genuinely interesting finding
/// in its own right (learned foraging behavior appears to matter a
/// great deal at longer horizons), but not what *this* calibration is
/// for. 2,000 is the point where both conditions still show real,
/// mid-range variance (random mean 47.8%, range 41.7-55.8%; tabular
/// mean 63.5%, range 40.0-81.7%, 5 seeds each) — not pinned to either
/// edge, same philosophy as the previous calibration. This happens to
/// land exactly at `FertilityConfig::default().gestation_ticks`
/// (2,000), which isn't quite enough for any pregnancy conceived after
/// tick 0 to complete — reproductive success is still expected to read
/// 0 for both brains at this tick count; that's an honest limitation
/// of this window, reported as such, not hidden.
pub const DEFAULT_TICKS: u32 = 2_000;
/// How many distinct world seeds to run per brain type by default.
/// Five is deliberately modest — see `docs/experiments/
/// survival-learning-comparison.md` for why this run doesn't claim
/// more statistical power than five seeds can support.
pub const DEFAULT_SEED_COUNT: u64 = 5;
/// Arbitrary base offset so default experiment seeds don't collide
/// with the specific seeds `tests/integration`'s B5.2 tests use
/// (10, 11, 12) — purely to avoid confusion when reading logs/reports
/// side by side, not a correctness requirement.
pub const DEFAULT_SEED_BASE: u64 = 100;

/// How fast hunger/energy drift per tick absent any action — a
/// tick-loop-level choice (how demanding the environment is), distinct
/// from `biology::MetabolicConfig` (what happens once hunger/energy
/// cross a threshold, a biology-level choice). See the calibration
/// notes in `docs/experiments/survival-learning-comparison.md` for why
/// these specific values were chosen to avoid a floor/ceiling effect
/// over `DEFAULT_TICKS`.
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;

/// How many tiles away a forager can sense a food patch — real
/// hunter-gatherer foraging (SPEC-survival-learning.md §14.2/§17): food
/// is perceived by relative direction/distance/abundance, never a
/// region-wide semantic quantity, and is only reachable by actually
/// moving to it. Defined once here and reused by every `*_experiment`
/// module: this is a shared *sensing capability*, not a per-experiment
/// calibration knob (unlike e.g. `cognitive_evolution_experiment`'s own
/// `FOOD_CAPACITY`/`FOOD_REGEN_RATE`, which genuinely are tuned per
/// experiment) — every prior copy of this constant across the crate's
/// experiment modules used this same value.
pub(crate) const FOOD_SENSING_RANGE: u32 = 12;

/// How much energy one unit of consumed food restores, in addition to
/// the equivalent hunger reduction — split by
/// [`ecology::ResourceKind::is_hunted`]: hunted kinds (animal biomass,
/// fish) are scarcer on most terrain (see `ecology::foraging_kinds_for`'s
/// weights) but pay off more per unit when found; gathered kinds
/// (plants, water) are the reliable, lower-payoff baseline — mirrors
/// `crates/simulation-core::energy_restored_per_unit_food`, duplicated
/// rather than shared since this crate deliberately doesn't depend on
/// simulation-core (see this file's module doc).
pub(crate) fn energy_restored_per_unit_food(kind: ecology::ResourceKind) -> f32 {
    if kind.is_hunted() {
        0.12
    } else {
        0.05
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrainKind {
    Random,
    Tabular,
    Linear,
}

impl BrainKind {
    pub fn label(&self) -> &'static str {
        match self {
            BrainKind::Random => "random",
            BrainKind::Tabular => "tabular-sarsa",
            BrainKind::Linear => "linear",
        }
    }

    fn spawn(&self, seed: u64) -> Box<dyn Brain> {
        match self {
            BrainKind::Random => Box::new(brain_random::RandomBrain::new(seed)),
            BrainKind::Tabular => Box::new(brain_tabular::TabularBrain::with_defaults(seed)),
            BrainKind::Linear => Box::new(brain_linear::LinearBrain::new(
                seed,
                brain_linear::LinearConfig::default(),
            )),
        }
    }
}

/// Outcomes measured from one (seed, brain kind) run. Deliberately
/// does not include anything from `experiment_api::ExperimentProvenance`
/// — that crate records *setup*, this struct records *results*; see
/// `docs/mechanics/experiment-provenance.md`.
#[derive(Debug, Clone, Copy)]
pub struct RunMetrics {
    pub initial_population: u32,
    /// Total individuals alive at the end, founders *and* newborns.
    /// Kept for reference, but deliberately NOT what `survival_rate`
    /// divides by — see that method's doc comment.
    pub final_population: u32,
    /// How many of the ORIGINAL founders (not newborns) are still
    /// alive at the end of the run.
    pub founders_alive_at_end: u32,
    pub deaths: u32,
    pub births: u32,
    /// `None` if nobody died during the run (lifespan is then
    /// unmeasurable, not zero — reported as such, not silently
    /// defaulted to 0.0).
    pub average_lifespan_ticks: Option<f64>,
    pub migrations: u64,
}

impl RunMetrics {
    /// Fraction of the *original founders* still alive at the end of
    /// the run — the "survival rate" named in
    /// `SPEC-survival-learning.md`'s Success Criterion 5. Deliberately
    /// NOT `final_population / initial_population`: with reproduction
    /// live, `final_population` includes newborns, which can make that
    /// ratio exceed 100% even while founders are dying — a population
    /// *growth* figure, not a *survival* figure. Founders are
    /// identified by their id range (see `run_and_measure`'s id
    /// allocation: founders come from `generate_founders`, newborns
    /// start at `10_000_000`, well above any founder id for 6 regions
    /// of 20).
    pub fn survival_rate(&self) -> f64 {
        f64::from(self.founders_alive_at_end) / f64::from(self.initial_population)
    }

    /// Births per founder — the "reproductive success" metric named in
    /// the same criterion.
    pub fn reproductive_success(&self) -> f64 {
        f64::from(self.births) / f64::from(self.initial_population)
    }
}

struct RegionRuntime {
    map: RegionMap,
    food: ForagingGrid,
}

struct Pending {
    observation: Observation,
    action: motor::ActionIntent,
    reward: f32,
}

struct Individual {
    id: IndividualId,
    region: RegionId,
    position: LocalPosition,
    traits: Traits,
    biology: BiologicalState,
    brain: Box<dyn Brain>,
    pending: Option<Pending>,
    pregnancy: Option<Pregnancy>,
    generation: u32,
    birth_tick: u64,
    is_founder: bool,
    /// Where this individual has found food before. Written on every
    /// successful `Ingest`, read every tick to bias its own next
    /// `Observation` — see `docs/mechanics/spatial-memory-wiring.md`.
    spatial_memory: memory::SpatialMemory,
}

/// Newborn ids are allocated starting here (see `run_and_measure`),
/// comfortably above any founder id for 6 regions x 20 founders
/// (`biology::founders` allocates `region * 1_000_000 + index`, capped
/// well under this for any realistic region/founder count).
const FIRST_NEWBORN_ID: u64 = 10_000_000;

/// The first tile (in row-major scan order) whose terrain is passable
/// — used to place every founder/newborn at a shared, deterministic
/// starting position. Panics if a region has none, which would mean
/// region generation itself is broken (a guarantee `geography` is
/// expected to uphold, not something any caller here can recover
/// from). Defined once and reused by every `*_experiment` module in
/// this crate whose tick loop doesn't need `motor::evaluate_action`'s
/// extra legality checks (compare `technology_experiment.rs` and its
/// siblings, which use a different, boundary-check-based variant with
/// a non-panicking fallback — a genuine, intentional behavioral
/// difference, not consolidated here).
pub(crate) fn first_passable_tile(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            if region.tile_at(x, y).terrain.is_passable() {
                return LocalPosition { x, y };
            }
        }
    }
    panic!("a generated region must contain at least one passable tile");
}

/// The first tile (in row-major scan order) a `NoOp` action actually
/// evaluates as legal to stand on — a stricter, `motor::evaluate_action`-
/// backed check than [`first_passable_tile`]'s plain terrain lookup,
/// used by every `*_experiment` module scoped to a single region with
/// no migration (where a boundary-crossing-style legality check is the
/// more natural fit than reaching for the full founder-placement path).
/// Falls back to `(0, 0)` rather than panicking if no tile passes —
/// unlike [`first_passable_tile`], this variant's callers treat "no
/// legal tile found" as a condition to proceed from anyway rather than
/// a sign generation itself is broken. Defined once and reused rather
/// than redefined per module: this exact implementation (body and
/// fallback) was duplicated identically five times before.
pub(crate) fn first_tile_passable_by_no_op_check(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            let pos = LocalPosition { x, y };
            if evaluate_action(
                motor::ActionIntent {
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

/// Smell is shorter-range than sight: only a signal within this
/// fraction of the forage-sensing range is close enough to register
/// in the smell channel too, even though the same single grid query
/// serves both.
const SMELL_RANGE_FRACTION: f32 = 0.25;

/// The real-vs-remembered equivalent of `ForageSignal`: direction (unit
/// vector) and salience toward the single most-salient location in an
/// individual's `SpatialMemory`, or `None` on an empty memory. Pure and
/// hand-testable, per `docs/mechanics/spatial-memory-wiring.md`'s
/// `internal[4..7]` convention — slot 4/5 = direction_x/y, slot 6 =
/// salience, matching the already-proven isolated wiring in
/// `tests/integration/tests/spatial_memory_biases_movement.rs`.
fn spatial_memory_signal(
    position: LocalPosition,
    memory: &memory::SpatialMemory,
) -> Option<(f32, f32, f32)> {
    let (location, salience) = memory.strongest()?;
    let dx = (location.0 - position.x as i32) as f32;
    let dy = (location.1 - position.y as i32) as f32;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance < f32::EPSILON {
        return Some((0.0, 0.0, salience));
    }
    Some((dx / distance, dy / distance, salience))
}

fn sense(
    biology: &BiologicalState,
    forage_signal: Option<ForageSignal>,
    spatial_signal: Option<(f32, f32, f32)>,
) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    if let Some((dx, dy, salience)) = spatial_signal {
        internal[4] = dx;
        internal[5] = dy;
        internal[6] = salience;
    }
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
    Observation::new(
        internal,
        visual,
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
        smell,
    )
}

/// Returns the amount of food actually consumed this tick (0.0 if none
/// — dead, no `Ingest`, or no patch at this position), so the caller
/// can decide whether this location is now worth remembering.
fn apply_tick_biology(
    biology: &mut BiologicalState,
    lifespan_ticks: f32,
    action: motor::ActionIntent,
    position: LocalPosition,
    food: &mut ForagingGrid,
    metabolic_config: &MetabolicConfig,
) -> f32 {
    if !biology.is_alive() {
        return 0.0;
    }
    let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
    let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);
    let mut consumed = 0.0;
    if matches!(action.kind, ActionKind::Ingest) {
        let (amount, kind) = food.consume_at_with_kind(position.x, position.y, 0.3);
        consumed = amount;
        if let Some(kind) = kind.filter(|_| consumed > 0.0) {
            let _ = biology.adjust_hunger(-consumed);
            let _ = biology.adjust_energy(consumed * energy_restored_per_unit_food(kind));
        }
    }
    apply_metabolic_consequences(biology, metabolic_config);
    if biology.is_alive() {
        let _ = biology.advance_age(1.0, lifespan_ticks);
    }
    consumed
}

/// A fast, deterministic 64-bit mixer used by every experiment's birth
/// seeding (deriving a newborn's brain-init seed from the world seed
/// plus the newborn's id) — not cryptographic, just needs to scatter
/// adjacent inputs well. Defined once here and reused by every
/// `*_experiment` module (rather than redefined per module) because
/// it's an identical, parameterless algorithm with no per-experiment
/// variation to justify separate copies.
pub(crate) fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Run one (seed, brain kind) experiment and measure outcomes. This is
/// the same real wiring `tests/integration`'s B5.2 capstone proves
/// works at scale (geography -> ecology -> biology -> senses -> motor
/// -> brain, with migration and reproduction live) — written again
/// here rather than imported, because B5.2's version lives in a test
/// binary (not a library target) and is deliberately full of hard
/// `assert!`s appropriate to a proof, not a measurement run. Both
/// consume the same underlying crates; this is not a second
/// implementation of the simulation rules themselves.
#[allow(clippy::too_many_lines)]
pub fn run_and_measure(
    seed: u64,
    brain_kind: BrainKind,
    ticks: u32,
    region_count: u64,
    founders_per_region: u32,
) -> RunMetrics {
    let layout = WorldTopology::flat_six_region_grid();
    let boundary_config = BoundaryConfig::default();
    let fertility_config = FertilityConfig::default();
    let mutation_config = MutationConfig::default();
    let lifespan_range = LifespanRange::default();
    let metabolic_config = MetabolicConfig::default();

    let mut regions: HashMap<RegionId, RegionRuntime> = HashMap::new();
    let mut individuals: Vec<Individual> = Vec::new();

    for index in 0..region_count {
        let region_id = RegionId::new(index);
        let map = generate_region(seed, region_id);
        let start = first_passable_tile(&map);
        let food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
        regions.insert(region_id, RegionRuntime { map, food });
        for founder in generate_founders(seed, region_id, founders_per_region) {
            individuals.push(Individual {
                id: founder.id,
                region: region_id,
                position: start,
                traits: founder.traits,
                biology: founder.biology,
                brain: brain_kind.spawn(seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15)),
                pending: None,
                pregnancy: None,
                generation: 0,
                birth_tick: 0,
                is_founder: true,
                spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            });
        }
    }

    let initial_population = individuals.len() as u32;
    let mut next_individual_id: u64 = FIRST_NEWBORN_ID;
    let mut deaths: u32 = 0;
    let mut births: u32 = 0;
    let mut migrations: u64 = 0;
    let mut lifespan_sum: f64 = 0.0;
    let mut lifespan_count: u64 = 0;

    for tick in 0..ticks as u64 {
        for region in regions.values_mut() {
            region.food.regenerate_all();
        }

        for ind in individuals.iter_mut() {
            if !ind.biology.is_alive() {
                continue;
            }
            let observation = {
                let region = regions.get(&ind.region).expect("region must exist");
                let forage_signal =
                    region
                        .food
                        .nearest_within(ind.position.x, ind.position.y, FOOD_SENSING_RANGE);
                let spatial_signal = spatial_memory_signal(ind.position, &ind.spatial_memory);
                sense(&ind.biology, forage_signal, spatial_signal)
            };
            let action = ind.brain.decide(&observation);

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

            if let ActionKind::Move(direction) = action.kind {
                let source_region = ind.region;
                let eval = {
                    let region = regions.get(&source_region).expect("region must exist");
                    evaluate_action(action, true, ind.position, &region.map)
                };
                if let Err(ActionError::OutOfBounds) = eval {
                    if let Some(destination_region) = layout.neighbor(source_region, direction) {
                        let destination_map = &regions
                            .get(&destination_region)
                            .expect("neighbor region must exist")
                            .map;
                        if let Ok((new_region, new_position)) = attempt_boundary_crossing(
                            &layout,
                            &boundary_config,
                            source_region,
                            ind.position,
                            direction,
                            destination_map,
                        ) {
                            ind.region = new_region;
                            ind.position = new_position;
                            migrations += 1;
                        }
                    }
                } else if let Ok(new_position) = eval {
                    ind.position = new_position;
                }
            }

            let consumed = {
                let region = regions.get_mut(&ind.region).expect("region must exist");
                apply_tick_biology(
                    &mut ind.biology,
                    ind.traits.lifespan_ticks,
                    action,
                    ind.position,
                    &mut region.food,
                    &metabolic_config,
                )
            };
            if consumed > 0.0 {
                ind.spatial_memory.remember(
                    (ind.position.x as i32, ind.position.y as i32),
                    consumed,
                    tick,
                );
            }
            let after = ind.biology;

            let delta = BiologicalDelta::between(&before, &after);
            let reward = calculate_reward(&delta, &RewardWeights::default());

            if after.is_alive() {
                ind.pending = Some(Pending {
                    observation,
                    action,
                    reward,
                });
            } else {
                ind.brain.learn(&Experience {
                    observation,
                    action,
                    reward,
                    next_observation: observation,
                    next_action: None,
                    terminal: true,
                });
                ind.pending = None;
                deaths += 1;
                lifespan_sum += (tick - ind.birth_tick) as f64;
                lifespan_count += 1;
            }
        }

        let region_ids: Vec<RegionId> = regions.keys().copied().collect();
        for region_id in region_ids {
            let eligible_females: Vec<usize> = individuals
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    i.region == region_id
                        && i.biology.sex() == Sex::Female
                        && i.biology.is_alive()
                        && !i.biology.is_pregnant()
                })
                .map(|(idx, _)| idx)
                .collect();
            for female_idx in eligible_females {
                let father_idx = individuals.iter().enumerate().position(|(idx, i)| {
                    idx != female_idx
                        && i.region == region_id
                        && i.biology.sex() == Sex::Male
                        && i.biology.is_alive()
                        && can_conceive(
                            individuals[female_idx].biology.is_alive(),
                            individuals[female_idx].biology.is_pregnant(),
                            individuals[female_idx].traits.fertility,
                            individuals[female_idx].biology.age_ticks(),
                            i.biology.is_alive(),
                            i.traits.fertility,
                            i.biology.age_ticks(),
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
        }

        let mut new_births: Vec<(
            IndividualId,
            RegionId,
            BiologicalState,
            Traits,
            u32,
            IndividualId,
        )> = Vec::new();
        for ind in &individuals {
            let Some(pregnancy) = &ind.pregnancy else {
                continue;
            };
            if !ind.biology.is_alive() {
                // A mother who died (e.g. of starvation) mid-gestation
                // does not give birth when her timer elapses — nothing
                // else clears a dead individual's `pregnancy` field, so
                // without this check a dead mother would still appear
                // to give birth, which makes no biological sense.
                continue;
            }
            if !pregnancy.is_ready_to_give_birth(tick, &fertility_config) {
                continue;
            }
            // The father's *traits* are needed for the newborn's genome
            // regardless of whether he's still alive at birth time —
            // conception already happened; only the mother being alive
            // through gestation is required for birth to occur.
            let Some(father) = individuals.iter().find(|i| i.id == pregnancy.father) else {
                continue;
            };
            debug_assert!(
                ind.biology.is_alive(),
                "a dead mother must never reach birth construction"
            );
            let child_id = IndividualId::new(next_individual_id);
            next_individual_id += 1;
            let mut birth_seed = seed ^ child_id.value();
            let newborn = give_birth(
                pregnancy,
                tick,
                &ind.traits,
                &father.traits,
                child_id,
                ind.region,
                ind.generation.max(father.generation) + 1,
                &mutation_config,
                &lifespan_range,
                splitmix64(&mut birth_seed),
                &fertility_config,
            )
            .expect("gestation readiness was just checked above");
            new_births.push((
                ind.id,
                ind.region,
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
        for (_mother_id, region_id, biology_state, traits, generation, child_id) in new_births {
            let start = first_passable_tile(&regions.get(&region_id).unwrap().map);
            individuals.push(Individual {
                id: child_id,
                region: region_id,
                position: start,
                traits,
                biology: biology_state,
                brain: brain_kind.spawn(seed ^ child_id.value().wrapping_mul(0x9E3779B97F4A7C15)),
                pending: None,
                pregnancy: None,
                generation,
                birth_tick: tick,
                is_founder: false,
                // Newborns start with empty acquired memory, same hard
                // rule as every other memory type in this project.
                spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            });
            births += 1;
        }
    }

    let final_population = individuals.iter().filter(|i| i.biology.is_alive()).count() as u32;
    let founders_alive_at_end = individuals
        .iter()
        .filter(|i| i.is_founder && i.biology.is_alive())
        .count() as u32;

    RunMetrics {
        initial_population,
        final_population,
        founders_alive_at_end,
        deaths,
        births,
        average_lifespan_ticks: (lifespan_count > 0).then(|| lifespan_sum / lifespan_count as f64),
        migrations,
    }
}

// --- Statistics -----------------------------------------------------
//
// The one part of this task with real, hand-verifiable logic, so it
// gets unit tests per this project's TDD standard rather than being
// trusted on sight.

pub fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Sample standard deviation (n-1 denominator). Returns 0.0 for fewer
/// than 2 values rather than NaN/panicking — a single-sample "spread"
/// is meaningfully zero for this report's purposes, not undefined.
pub fn sample_std_dev(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let m = mean(values);
    let variance = values.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (values.len() - 1) as f64;
    variance.sqrt()
}

/// Welch's t-statistic for two independent samples of possibly
/// unequal variance/size. Returns `None` if either sample has fewer
/// than 2 points (no variance estimate possible) or if the pooled
/// standard error is exactly zero (both samples are constant — the
/// statistic is undefined, not infinite-strength evidence).
///
/// This is deliberately the full statistic, not a p-value: with only
/// a handful of seeds, reporting a fabricated p-value would overstate
/// the rigor this experiment actually has. See
/// `docs/experiments/survival-learning-comparison.md` for how to read
/// this number responsibly (rule of thumb: |t| > ~2 is suggestive with
/// small samples, not proof).
pub fn welch_t_statistic(sample_a: &[f64], sample_b: &[f64]) -> Option<f64> {
    if sample_a.len() < 2 || sample_b.len() < 2 {
        return None;
    }
    let mean_a = mean(sample_a);
    let mean_b = mean(sample_b);
    let var_a = sample_std_dev(sample_a).powi(2);
    let var_b = sample_std_dev(sample_b).powi(2);
    let n_a = sample_a.len() as f64;
    let n_b = sample_b.len() as f64;
    let standard_error = (var_a / n_a + var_b / n_b).sqrt();
    if standard_error == 0.0 {
        return None;
    }
    Some((mean_a - mean_b) / standard_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_of_known_values_matches_hand_calculation() {
        assert!((mean(&[1.0, 2.0, 3.0, 4.0]) - 2.5).abs() < 1e-9);
    }

    #[test]
    fn sample_std_dev_of_known_values_matches_hand_calculation() {
        // [2, 4, 4, 4, 5, 5, 7, 9]: mean=5, sample variance=4.571428...,
        // std dev ~= 2.1380899.
        let values = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
        let sd = sample_std_dev(&values);
        assert!((sd - 2.1380899).abs() < 1e-6, "got {sd}");
    }

    #[test]
    fn sample_std_dev_of_a_single_value_is_zero_not_nan() {
        assert_eq!(sample_std_dev(&[42.0]), 0.0);
    }

    #[test]
    fn welch_t_statistic_of_identical_samples_is_zero() {
        let a = [1.0, 2.0, 3.0, 4.0, 5.0];
        let b = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(welch_t_statistic(&a, &b), Some(0.0));
    }

    #[test]
    fn welch_t_statistic_is_positive_when_sample_a_mean_is_higher() {
        let a = [10.0, 11.0, 12.0, 13.0, 14.0];
        let b = [1.0, 2.0, 3.0, 4.0, 5.0];
        let t = welch_t_statistic(&a, &b).expect("both samples have variance");
        assert!(t > 0.0, "expected positive t, got {t}");
    }

    #[test]
    fn welch_t_statistic_is_none_with_fewer_than_two_points() {
        assert_eq!(welch_t_statistic(&[1.0], &[1.0, 2.0, 3.0]), None);
    }

    #[test]
    fn welch_t_statistic_is_none_when_both_samples_are_constant() {
        // Zero variance on both sides -> zero standard error -> the
        // statistic is undefined, not an infinitely strong signal.
        assert_eq!(welch_t_statistic(&[5.0, 5.0], &[7.0, 7.0]), None);
    }

    #[test]
    fn spatial_memory_signal_on_an_empty_memory_is_none() {
        let empty = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
        assert_eq!(
            spatial_memory_signal(LocalPosition { x: 0, y: 0 }, &empty),
            None
        );
    }

    #[test]
    fn spatial_memory_signal_points_toward_the_remembered_location_hand_computed() {
        // 3-4-5 right triangle: from (0,0), a location at (3,4) is
        // distance 5 away, so the unit direction is (0.6, 0.8) exactly.
        let mut mem = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
        mem.remember((3, 4), 0.7, 0);
        let (dx, dy, salience) =
            spatial_memory_signal(LocalPosition { x: 0, y: 0 }, &mem).expect("memory is non-empty");
        assert!((dx - 0.6).abs() < 1e-6, "dx = {dx}");
        assert!((dy - 0.8).abs() < 1e-6, "dy = {dy}");
        assert!((salience - 0.7).abs() < 1e-6, "salience = {salience}");
    }

    #[test]
    fn spatial_memory_signal_standing_on_the_remembered_location_is_zero_vector_not_nan() {
        let mut mem = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
        mem.remember((5, 5), 0.9, 0);
        let (dx, dy, salience) =
            spatial_memory_signal(LocalPosition { x: 5, y: 5 }, &mem).expect("memory is non-empty");
        assert_eq!(dx, 0.0);
        assert_eq!(dy, 0.0);
        assert!(
            !dx.is_nan() && !dy.is_nan(),
            "zero distance must not divide by zero into NaN"
        );
        assert!((salience - 0.9).abs() < 1e-6);
    }

    #[test]
    fn run_and_measure_produces_a_nonzero_population_for_a_short_tabular_run() {
        let metrics = run_and_measure(DEFAULT_SEED_BASE, BrainKind::Tabular, 200, 2, 10);
        assert_eq!(metrics.initial_population, 20);
        assert!(
            metrics.final_population > 0,
            "population should not instantly go extinct"
        );
    }

    #[test]
    fn run_and_measure_produces_a_nonzero_population_for_a_short_random_run() {
        let metrics = run_and_measure(DEFAULT_SEED_BASE, BrainKind::Random, 200, 2, 10);
        assert_eq!(metrics.initial_population, 20);
        assert!(
            metrics.final_population > 0,
            "population should not instantly go extinct"
        );
    }

    #[test]
    fn survival_rate_is_founders_alive_not_total_population() {
        // 100 founders, 20 died, but 50 newborns pushed total headcount
        // to 130 — survival_rate must reflect the founders (80%), not
        // total_population/initial_population (130% — nonsensical as
        // a "survival" figure).
        let metrics = RunMetrics {
            initial_population: 100,
            final_population: 130,
            founders_alive_at_end: 80,
            deaths: 20,
            births: 50,
            average_lifespan_ticks: Some(500.0),
            migrations: 3,
        };
        assert!((metrics.survival_rate() - 0.8).abs() < 1e-9);
        assert!((metrics.reproductive_success() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_full_run_with_metabolic_consequences_active_actually_produces_starvation_deaths() {
        // The mechanic itself is unit-tested at its source
        // (crates/biology/src/metabolism.rs, now a continuous, slower-
        // accelerating curve calibrated against a realistic 1-3 week
        // starvation timescale rather than the old ~4-day one). What
        // this crate needs to confirm is that its own tick loop
        // actually calls it: given enough ticks, a run should produce
        // at least one death before reaching old age (lifespan is tens
        // of thousands of ticks), proving starvation/exhaustion — not
        // just aging — is a real cause of death in this wiring. This
        // check intentionally uses a larger tick budget than
        // DEFAULT_TICKS (the headline comparison's own window) — the
        // new, slower-death curve can take longer than DEFAULT_TICKS's
        // 1,000 to produce a death at all, which is correct, calibrated
        // behavior, not something to paper over by inflating
        // DEFAULT_TICKS itself (that's the headline comparison's own
        // calibration to revisit separately, not this sanity check's).
        // Uses Tabular, not Random: at DEFAULT_TICKS, random control
        // founders reliably survive at or near 100% (see DEFAULT_TICKS's
        // doc comment) — tabular reliably produces deaths within a
        // window a few multiples of DEFAULT_TICKS instead.
        const WIRING_CHECK_TICKS: u32 = 4 * DEFAULT_TICKS;
        let metrics = run_and_measure(
            DEFAULT_SEED_BASE,
            BrainKind::Tabular,
            WIRING_CHECK_TICKS,
            6,
            10,
        ); // 6 regions: WorldTopology::flat_six_region_grid() hardcodes a fixed 6-region/3-column topology (SPEC-world-topology-and-seafaring.md's equivalence baseline for RegionGridLayout::default()) regardless of region_count, so fewer regions risks a "neighbor region must exist" panic the moment any individual reaches an edge the layout believes has a neighbor that was never created (a real, pre-existing limitation, out of scope here).
        assert!(
            metrics.deaths > 0,
            "expected at least one death from starvation/exhaustion within {} ticks \
             (old age alone would take tens of thousands of ticks)",
            WIRING_CHECK_TICKS
        );
    }

    fn grid_with_a_guaranteed_patch(
        region: &RegionMap,
        seed: u64,
    ) -> (ForagingGrid, LocalPosition) {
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

    #[test]
    fn apply_tick_biology_with_no_food_patch_at_the_current_tile_restores_neither_hunger_nor_energy(
    ) {
        let region_id = RegionId::new(0);
        let map = generate_region(50, region_id);
        let mut empty = ForagingGrid::generate(
            &map,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            50,
        );

        let mut biology = BiologicalState::founder(Sex::Female);
        biology.adjust_hunger(0.5).unwrap();
        biology.adjust_energy(-0.5).unwrap();
        let before = biology;

        apply_tick_biology(
            &mut biology,
            100_000.0,
            motor::ActionIntent {
                kind: ActionKind::Ingest,
            },
            LocalPosition { x: 0, y: 0 },
            &mut empty,
            &MetabolicConfig::default(),
        );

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
    fn apply_tick_biology_at_a_real_food_patch_restores_both_hunger_and_energy() {
        let region_id = RegionId::new(0);
        let map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&map, 50);

        let mut biology = BiologicalState::founder(Sex::Female);
        biology.adjust_hunger(0.5).unwrap();
        biology.adjust_energy(-0.5).unwrap();
        let before = biology;

        apply_tick_biology(
            &mut biology,
            100_000.0,
            motor::ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            &MetabolicConfig::default(),
        );

        assert!(
            biology.hunger() < before.hunger(),
            "hunger must decrease after eating real food ({} -> {})",
            before.hunger(),
            biology.hunger()
        );
        assert!(
            biology.energy() > before.energy(),
            "energy must be restored after eating real food ({} -> {}) — the \
             previously-missing energy-restoration mechanic",
            before.energy(),
            biology.energy()
        );
    }

    #[test]
    fn successful_foraging_is_remembered_and_biases_the_signal_once_the_individual_moves_away() {
        // The full wiring chain this task closes: apply_tick_biology's
        // real `consumed` return value feeds spatial_memory.remember(),
        // and spatial_memory_signal() (fed into every real Observation
        // via `sense()`) then points back to that location from
        // elsewhere in the region — not just the two pieces tested in
        // isolation above and in `crates/memory`'s own test suite.
        let region_id = RegionId::new(0);
        let map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&map, 50);

        let mut biology = BiologicalState::founder(Sex::Female);
        biology.adjust_hunger(0.5).unwrap();
        let mut spatial_memory = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());

        // Nothing remembered yet — no bias before any foraging happens.
        assert_eq!(
            spatial_memory_signal(LocalPosition { x: 0, y: 0 }, &spatial_memory),
            None
        );

        let consumed = apply_tick_biology(
            &mut biology,
            100_000.0,
            motor::ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            &MetabolicConfig::default(),
        );
        assert!(consumed > 0.0, "the guaranteed patch must yield food");
        spatial_memory.remember(
            (patch_position.x as i32, patch_position.y as i32),
            consumed,
            0,
        );

        // Move away, then check the signal points back to the patch —
        // the real "return to a previously beneficial location" bias.
        let elsewhere = LocalPosition {
            x: (patch_position.x + 5) % REGION_SIZE,
            y: (patch_position.y + 5) % REGION_SIZE,
        };
        let (dx, dy, salience) = spatial_memory_signal(elsewhere, &spatial_memory)
            .expect("the patch must now be remembered");
        assert!(
            salience > 0.0,
            "salience must reflect the real consumed amount"
        );
        // Direction must point from `elsewhere` back toward the patch,
        // not an arbitrary vector — same sign as the true displacement
        // on each axis (zero displacement on an axis allows either
        // sign/zero, since the unit vector still has to normalize).
        let true_dx = patch_position.x as i32 - elsewhere.x as i32;
        let true_dy = patch_position.y as i32 - elsewhere.y as i32;
        if true_dx != 0 {
            assert_eq!(
                dx.signum(),
                true_dx.signum() as f32,
                "dx must point back toward the patch, not away from it"
            );
        }
        if true_dy != 0 {
            assert_eq!(
                dy.signum(),
                true_dy.signum() as f32,
                "dy must point back toward the patch, not away from it"
            );
        }
    }

    /// Diagnostic, not a pass/fail test: measures what the tabular
    /// brain's Q-table actually does over a realistic individual
    /// lifetime, to distinguish "the algorithm never gets a chance to
    /// learn" (near-zero state revisitation) from "it learns but the
    /// reward signal doesn't favour it" (revisitation is real but the
    /// policy doesn't improve). See docs/experiments/learning-signal-diagnosis.md.
    #[test]
    fn diagnostic_tabular_state_revisitation_and_reward_trend() {
        let seed = DEFAULT_SEED_BASE;
        let region_id = RegionId::new(0);
        let map = generate_region(seed, region_id);
        let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
        let start = first_passable_tile(&map);
        let metabolic_config = MetabolicConfig::default();
        let lifespan_range = LifespanRange::default();

        let founders = generate_founders(seed, region_id, 20);
        let mut total_decisions: u64 = 0;
        let mut total_new_entries: u64 = 0;
        let mut lifespans: Vec<u32> = Vec::new();
        let mut first_half_rewards: Vec<f64> = Vec::new();
        let mut second_half_rewards: Vec<f64> = Vec::new();

        for founder in founders {
            let mut brain = brain_tabular::TabularBrain::with_defaults(
                seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15),
            );
            let mut biology = founder.biology;
            let mut position = start;
            let mut pending: Option<(Observation, motor::ActionIntent, f32)> = None;
            let mut mem = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
            let mut lifetime_rewards: Vec<f64> = Vec::new();
            let mut ticks_alive: u32 = 0;

            for _tick in 0..DEFAULT_TICKS {
                if !biology.is_alive() {
                    break;
                }
                ticks_alive += 1;
                food.regenerate_all();
                let forage_signal = food.nearest_within(position.x, position.y, FOOD_SENSING_RANGE);
                let spatial_signal = spatial_memory_signal(position, &mem);
                let observation = sense(&biology, forage_signal, spatial_signal);

                let before_len = brain.q_table_len();
                let action = brain.decide(&observation);
                total_decisions += 1;

                if let Some((prev_obs, prev_action, prev_reward)) = pending.take() {
                    brain.learn(&Experience {
                        observation: prev_obs,
                        action: prev_action,
                        reward: prev_reward,
                        next_observation: observation,
                        next_action: Some(action),
                        terminal: false,
                    });
                    // learn() is where a (state, action) pair actually
                    // gets written into the table — check growth here,
                    // not after decide(), which only reads.
                    let after_len = brain.q_table_len();
                    if after_len > before_len {
                        total_new_entries += 1;
                    }
                }

                let before = biology;
                if let ActionKind::Move(_) = action.kind {
                    if let Ok(new_pos) = evaluate_action(action, true, position, &map) {
                        position = new_pos;
                    }
                } else if matches!(action.kind, ActionKind::Ingest) {
                    let (consumed, kind) = food.consume_at_with_kind(position.x, position.y, 0.3);
                    if let Some(kind) = kind.filter(|_| consumed > 0.0) {
                        let _ = biology.adjust_hunger(-consumed);
                        let _ = biology.adjust_energy(consumed * energy_restored_per_unit_food(kind));
                        mem.remember(
                            (position.x as i32, position.y as i32),
                            consumed,
                            _tick as u64,
                        );
                    }
                }
                let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
                let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);
                apply_metabolic_consequences(&mut biology, &metabolic_config);
                let _ = biology.advance_age(1.0, lifespan_range.max_ticks);

                let delta = BiologicalDelta::between(&before, &biology);
                let reward = calculate_reward(&delta, &RewardWeights::default());
                lifetime_rewards.push(reward as f64);
                pending = Some((observation, action, reward));
            }

            lifespans.push(ticks_alive);
            let mid = lifetime_rewards.len() / 2;
            first_half_rewards.extend(&lifetime_rewards[..mid]);
            second_half_rewards.extend(&lifetime_rewards[mid..]);
        }

        let revisit_rate = if total_decisions > 0 {
            1.0 - (total_new_entries as f64 / total_decisions as f64)
        } else {
            0.0
        };
        let mean_lifespan: f64 =
            lifespans.iter().map(|&l| l as f64).sum::<f64>() / lifespans.len() as f64;

        println!(
            "DIAGNOSTIC: decisions={total_decisions} new_entries={total_new_entries} \
             revisit_rate={revisit_rate:.4} mean_lifespan_ticks={mean_lifespan:.1} \
             first_half_mean_reward={:.5} second_half_mean_reward={:.5}",
            mean(&first_half_rewards),
            mean(&second_half_rewards),
        );

        // Not a tight assertion on the numbers (this is a diagnostic,
        // the printed values are the actual finding) — just confirm
        // the run executed for real (nonzero decisions, at least one
        // individual survived long enough to produce data).
        assert!(total_decisions > 0);
        assert!(!lifespans.is_empty());
    }

    /// True if hunger/energy are far enough into the starvation/
    /// exhaustion zone that `apply_metabolic_consequences` would apply
    /// damage *this* tick. Pure and hand-testable before trusting it on
    /// a real run — see the test immediately below.
    ///
    /// Under the continuous deficit-curve model (replacing the old
    /// binary threshold), "the zone" means "where
    /// `apply_metabolic_consequences` applies any nonzero damage at
    /// all" — i.e. past the curve's onset point, not past some single
    /// flat cutoff. Damage still *scales* smoothly within the zone;
    /// this helper only reports whether it's nonzero, for the
    /// time-in-zone diagnostic below.
    fn in_metabolic_danger_zone(hunger: f32, energy: f32, config: &MetabolicConfig) -> bool {
        hunger > config.starvation_onset_hunger || energy < config.exhaustion_onset_energy
    }

    #[test]
    fn in_metabolic_danger_zone_matches_the_real_onset_boundaries() {
        let config = MetabolicConfig::default();
        assert!(!in_metabolic_danger_zone(
            config.starvation_onset_hunger,
            config.exhaustion_onset_energy,
            &config
        ));
        assert!(in_metabolic_danger_zone(
            config.starvation_onset_hunger + 0.01,
            0.5,
            &config
        ));
        assert!(!in_metabolic_danger_zone(
            config.starvation_onset_hunger - 0.01,
            0.5,
            &config
        ));
        assert!(in_metabolic_danger_zone(
            0.5,
            config.exhaustion_onset_energy - 0.01,
            &config
        ));
        assert!(!in_metabolic_danger_zone(
            0.5,
            config.exhaustion_onset_energy + 0.01,
            &config
        ));
        // both at once must still count as exactly one danger tick, not
        // double-counted by the caller (the caller increments once per
        // tick based on this single bool, not once per triggered zone).
        assert!(in_metabolic_danger_zone(
            config.starvation_onset_hunger + 0.01,
            config.exhaustion_onset_energy - 0.01,
            &config
        ));
    }

    /// Diagnostic, not a pass/fail test: tests the hypothesis that
    /// tabular's higher movement rate (51% of ticks vs. random's ~14%,
    /// per `docs/experiments/learning-signal-diagnosis.md`) burns
    /// through hunger/energy faster between successful `Ingest`s,
    /// producing more *time spent inside the binary damage-threshold
    /// zone* despite tabular's 9x better foraging success rate — a
    /// specific, narrower claim than "net energy balance" (ruled out:
    /// movement has no energy cost distinct from any other action in
    /// this tick loop, see `project_food_and_energy_gap.md`'s second
    /// round). See docs/experiments/learning-signal-diagnosis.md.
    #[test]
    fn diagnostic_danger_zone_time_random_vs_tabular() {
        let metabolic_config = MetabolicConfig::default();
        for kind in [BrainKind::Random, BrainKind::Tabular] {
            let mut total_ticks_alive: u64 = 0;
            let mut total_danger_ticks: u64 = 0;
            let mut total_damage: f64 = 0.0;

            for seed_offset in 0..DEFAULT_SEED_COUNT {
                let seed = DEFAULT_SEED_BASE + seed_offset;
                let region_id = RegionId::new(0);
                let map = generate_region(seed, region_id);
                let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
                let start = first_passable_tile(&map);
                let lifespan_range = LifespanRange::default();
                let founders = generate_founders(seed, region_id, 20);

                for founder in founders {
                    let mut brain =
                        kind.spawn(seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15));
                    let mut biology = founder.biology;
                    let mut position = start;
                    let mut pending: Option<(Observation, motor::ActionIntent, f32)> = None;
                    let mut mem =
                        memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());

                    for _tick in 0..DEFAULT_TICKS {
                        if !biology.is_alive() {
                            break;
                        }
                        total_ticks_alive += 1;
                        food.regenerate_all();
                        let forage_signal =
                            food.nearest_within(position.x, position.y, FOOD_SENSING_RANGE);
                        let spatial_signal = spatial_memory_signal(position, &mem);
                        let observation = sense(&biology, forage_signal, spatial_signal);
                        let action = brain.decide(&observation);

                        if let Some((prev_obs, prev_action, prev_reward)) = pending.take() {
                            brain.learn(&Experience {
                                observation: prev_obs,
                                action: prev_action,
                                reward: prev_reward,
                                next_observation: observation,
                                next_action: Some(action),
                                terminal: false,
                            });
                        }

                        let before = biology;
                        if let ActionKind::Move(_) = action.kind {
                            if let Ok(new_pos) = evaluate_action(action, true, position, &map) {
                                position = new_pos;
                            }
                        } else if matches!(action.kind, ActionKind::Ingest) {
                            let (consumed, kind) =
                                food.consume_at_with_kind(position.x, position.y, 0.3);
                            if let Some(kind) = kind.filter(|_| consumed > 0.0) {
                                let _ = biology.adjust_hunger(-consumed);
                                let _ = biology
                                    .adjust_energy(consumed * energy_restored_per_unit_food(kind));
                                mem.remember(
                                    (position.x as i32, position.y as i32),
                                    consumed,
                                    _tick as u64,
                                );
                            }
                        }
                        let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
                        let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);

                        // Measure danger-zone membership and the health
                        // this tick's consequence actually removes,
                        // *before* applying it for real, using the same
                        // threshold logic apply_metabolic_consequences
                        // uses internally.
                        if in_metabolic_danger_zone(
                            biology.hunger(),
                            biology.energy(),
                            &metabolic_config,
                        ) {
                            total_danger_ticks += 1;
                            let health_before = biology.health();
                            apply_metabolic_consequences(&mut biology, &metabolic_config);
                            total_damage += f64::from(health_before - biology.health());
                        } else {
                            apply_metabolic_consequences(&mut biology, &metabolic_config);
                        }
                        let _ = biology.advance_age(1.0, lifespan_range.max_ticks);

                        let delta = BiologicalDelta::between(&before, &biology);
                        let reward = calculate_reward(&delta, &RewardWeights::default());
                        pending = Some((observation, action, reward));
                    }
                }
            }

            let danger_fraction = total_danger_ticks as f64 / total_ticks_alive as f64;
            let damage_per_danger_tick = if total_danger_ticks > 0 {
                total_damage / total_danger_ticks as f64
            } else {
                0.0
            };
            println!(
                "DIAGNOSTIC danger-zone [{}]: total_ticks_alive={total_ticks_alive} \
                 danger_ticks={total_danger_ticks} danger_fraction={danger_fraction:.4} \
                 total_damage={total_damage:.4} damage_per_danger_tick={damage_per_danger_tick:.4}",
                kind.label(),
            );
        }
    }

    /// Diagnostic: isolates whether tabular SARSA's null result is
    /// specific to the tabular architecture (a function-approximating
    /// brain that generalizes via shared weights, instead of needing
    /// many repeats of the exact discretized state, should behave
    /// differently) or a property of the environment/reward signal
    /// that would affect any architecture equally.
    #[test]
    fn diagnostic_three_way_survival_comparison_random_tabular_linear() {
        let mut survival: HashMap<&'static str, Vec<f64>> = HashMap::new();
        for kind in [BrainKind::Random, BrainKind::Tabular, BrainKind::Linear] {
            let mut rates = Vec::new();
            for seed_offset in 0..DEFAULT_SEED_COUNT {
                let seed = DEFAULT_SEED_BASE + seed_offset;
                let metrics = run_and_measure(
                    seed,
                    kind,
                    DEFAULT_TICKS,
                    DEFAULT_REGION_COUNT,
                    DEFAULT_FOUNDERS_PER_REGION,
                );
                rates.push(metrics.survival_rate());
            }
            println!(
                "DIAGNOSTIC 3-way [{}]: rates={:?} mean={:.4}",
                kind.label(),
                rates,
                mean(&rates)
            );
            survival.insert(kind.label(), rates);
        }
        let random = &survival["random"];
        let tabular = &survival["tabular-sarsa"];
        let linear = &survival["linear"];
        println!(
            "DIAGNOSTIC 3-way Welch's t: tabular-vs-random={:?} linear-vs-random={:?}",
            welch_t_statistic(tabular, random),
            welch_t_statistic(linear, random)
        );
        assert_eq!(random.len(), DEFAULT_SEED_COUNT as usize);
    }

    /// Diagnostic: does a trained brain degenerate into disproportionately
    /// choosing one locally-rewarding action (e.g. `Ingest`) regardless of
    /// context, instead of learning to navigate toward food first? A
    /// pure delta-based reward never penalises a failed `Ingest` beyond
    /// the universal per-tick metabolic drain every action already pays
    /// — so "always try to eat" has no worse expected value than any
    /// other non-productive action, and SARSA/linear credit assignment
    /// across a multi-step Move-then-Ingest chain is much harder to
    /// learn than that single-step "it's never actively bad" fact.
    #[test]
    fn diagnostic_action_distribution_tabular_vs_random() {
        for kind in [BrainKind::Random, BrainKind::Tabular] {
            let seed = DEFAULT_SEED_BASE;
            let region_id = RegionId::new(0);
            let map = generate_region(seed, region_id);
            let mut food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
            let start = first_passable_tile(&map);
            let metabolic_config = MetabolicConfig::default();
            let lifespan_range = LifespanRange::default();
            let founders = generate_founders(seed, region_id, 20);

            let mut action_counts: HashMap<&'static str, u64> = HashMap::new();
            let mut total: u64 = 0;
            let mut successful_ingests: u64 = 0;
            let mut attempted_ingests: u64 = 0;

            for founder in founders {
                let mut brain =
                    kind.spawn(seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15));
                let mut biology = founder.biology;
                let mut position = start;
                let mut pending: Option<(Observation, motor::ActionIntent, f32)> = None;
                let mut mem = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());

                for _tick in 0..DEFAULT_TICKS {
                    if !biology.is_alive() {
                        break;
                    }
                    food.regenerate_all();
                    let forage_signal =
                        food.nearest_within(position.x, position.y, FOOD_SENSING_RANGE);
                    let spatial_signal = spatial_memory_signal(position, &mem);
                    let observation = sense(&biology, forage_signal, spatial_signal);
                    let action = brain.decide(&observation);
                    total += 1;
                    let label = match action.kind {
                        ActionKind::Move(_) => "Move",
                        ActionKind::Rotate(_) => "Rotate",
                        ActionKind::Grasp => "Grasp",
                        ActionKind::Release => "Release",
                        ActionKind::Ingest => "Ingest",
                        ActionKind::Rest => "Rest",
                        ActionKind::Vocalise(_) => "Vocalise",
                        ActionKind::NoOp => "NoOp",
                        _ => "Other",
                    };
                    *action_counts.entry(label).or_insert(0) += 1;

                    if let Some((prev_obs, prev_action, prev_reward)) = pending.take() {
                        brain.learn(&Experience {
                            observation: prev_obs,
                            action: prev_action,
                            reward: prev_reward,
                            next_observation: observation,
                            next_action: Some(action),
                            terminal: false,
                        });
                    }

                    let before = biology;
                    if let ActionKind::Move(_) = action.kind {
                        if let Ok(new_pos) = evaluate_action(action, true, position, &map) {
                            position = new_pos;
                        }
                    } else if matches!(action.kind, ActionKind::Ingest) {
                        attempted_ingests += 1;
                        let (consumed, kind) = food.consume_at_with_kind(position.x, position.y, 0.3);
                        if let Some(kind) = kind.filter(|_| consumed > 0.0) {
                            successful_ingests += 1;
                            let _ = biology.adjust_hunger(-consumed);
                            let _ = biology.adjust_energy(consumed * energy_restored_per_unit_food(kind));
                            mem.remember(
                                (position.x as i32, position.y as i32),
                                consumed,
                                _tick as u64,
                            );
                        }
                    }
                    let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
                    let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);
                    apply_metabolic_consequences(&mut biology, &metabolic_config);
                    let _ = biology.advance_age(1.0, lifespan_range.max_ticks);
                    let delta = BiologicalDelta::between(&before, &biology);
                    let reward = calculate_reward(&delta, &RewardWeights::default());
                    pending = Some((observation, action, reward));
                }
            }

            let ingest_success_rate = if attempted_ingests > 0 {
                successful_ingests as f64 / attempted_ingests as f64
            } else {
                0.0
            };
            println!(
                "DIAGNOSTIC action-distribution [{}]: total={total} counts={action_counts:?} \
                 ingest_attempts={attempted_ingests} ({:.1}% of actions) \
                 ingest_success_rate={ingest_success_rate:.4}",
                kind.label(),
                100.0 * attempted_ingests as f64 / total as f64,
            );
        }
    }

    #[test]
    #[ignore = "ad-hoc calibration sweep, not part of the regular suite"]
    fn calibration_sweep_find_a_non_saturated_tick_window() {
        for ticks in [1_400u32, 1_600, 1_800, 2_000, 2_200, 2_400, 2_600] {
            for kind in [BrainKind::Random, BrainKind::Tabular] {
                let rates: Vec<f64> = (100..105)
                    .map(|seed| run_and_measure(seed, kind, ticks, 6, 20).survival_rate())
                    .collect();
                let mean = rates.iter().sum::<f64>() / rates.len() as f64;
                println!(
                    "ticks={ticks} kind={:?} mean_survival={mean:.3} per_seed={rates:?}",
                    kind
                );
            }
        }
    }
}
