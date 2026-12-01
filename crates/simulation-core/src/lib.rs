//! The canonical per-individual regional tick transition (sense ->
//! decide -> act -> consequences -> learn), extracted from
//! `applications/experiment-runner`'s `run_and_measure` so both the
//! experiment harness and `applications/region-node` (the real
//! deployable binary) run the exact same simulation rules instead of
//! two independently-maintained copies. This closes finding I1 from
//! the independent review ("the central unfinished step").
//!
//! Reproduction and cross-region migration orchestration stay in each
//! caller for now (`experiment-runner` already has its own; wiring
//! `region-node` to them is legitimate, explicitly-scoped follow-up
//! work) — this crate owns the single-tick, single-individual
//! transition and the shared data shapes it operates on.

use biology::{
    apply_metabolic_consequences, calculate_reward, BiologicalDelta, BiologicalState,
    MetabolicConfig, RewardWeights,
};
use brain_api::{Brain, Experience};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid, ResourceKind};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::{IndividualId, RegionId};
use migration::{attempt_boundary_crossing, BoundaryConfig, RegionGridLayout};
use motor::{evaluate_action, ActionError, ActionIntent, ActionKind, Direction, LocalPosition};
use senses::Observation;
use std::collections::HashMap;

/// Passive per-tick biological drift, applied regardless of action.
pub const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
pub const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;

/// How many tiles away a forager can sense a food patch.
pub const FOOD_SENSING_RANGE: u32 = 12;

/// How much energy one unit of consumed food restores, in addition to
/// the equivalent hunger reduction — split by [`ResourceKind::is_hunted`]:
/// hunted kinds (animal biomass, fish) are scarcer on most terrain (see
/// `ecology::foraging_kinds_for`'s weights) but pay off more per unit
/// when found; gathered kinds (plants, water) are the reliable, lower-
/// payoff baseline. Pairs with `ecology::ForagingConfig`'s matching
/// regeneration-rate split.
pub fn energy_restored_per_unit_food(kind: ResourceKind) -> f32 {
    // Gathering stays at the original flat-config level — some terrain
    // (Desert) only ever offers gathering, never hunting, so gathering
    // must not get worse than before just because hunting now exists
    // as a bonus on top.
    if kind.is_hunted() {
        0.12
    } else {
        0.05
    }
}

/// Only a forage/spatial signal within this fraction of the sensing
/// range is close enough to also register in the smell channel.
pub const SMELL_RANGE_FRACTION: f32 = 0.25;

/// One region's generated terrain plus its live foraging state.
pub struct RegionRuntime {
    pub map: RegionMap,
    pub food: ForagingGrid,
}

impl RegionRuntime {
    /// Deterministically generates a region's terrain and an initial
    /// foraging grid for it, from the world seed and region id.
    pub fn generate(seed: u64, region_id: RegionId) -> Self {
        let map = generate_region(seed, region_id);
        let food = ForagingGrid::generate(&map, &ForagingConfig::default(), seed);
        Self { map, food }
    }
}

/// An in-flight (observation, action, reward) awaiting the next tick's
/// (observation, action) to complete an on-policy SARSA `learn()` call.
pub struct Pending {
    pub observation: Observation,
    pub action: ActionIntent,
    pub reward: f32,
}

pub struct SimIndividual {
    pub id: IndividualId,
    pub region: RegionId,
    pub position: LocalPosition,
    pub traits: biology::Traits,
    pub biology: BiologicalState,
    pub brain: Box<dyn Brain>,
    pub pending: Option<Pending>,
    pub spatial_memory: memory::SpatialMemory,
}

/// The first passable tile in a region, used as every founder's
/// starting position (deterministic — same region always yields the
/// same start).
pub fn first_passable_tile(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            if region.tile_at(x, y).terrain.is_passable() {
                return LocalPosition { x, y };
            }
        }
    }
    panic!("a generated region must contain at least one passable tile");
}

/// Real-vs-remembered equivalent of `ForageSignal`: direction (unit
/// vector) and salience toward the single most-salient location in an
/// individual's `SpatialMemory`, or `None` on an empty memory.
pub fn spatial_memory_signal(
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

/// Builds this tick's bounded, non-semantic `Observation` from an
/// individual's real biological state and what it can currently sense.
pub fn sense(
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

/// Applies one tick's passive drift, `Ingest` consequences (if the
/// action was `Ingest` and a real food patch is at `position`),
/// starvation/exhaustion, and ageing. Returns the amount of food
/// actually consumed (0.0 if none), so the caller can decide whether
/// this location is now worth remembering.
pub fn apply_tick_biology(
    biology: &mut BiologicalState,
    lifespan_ticks: f32,
    action: ActionIntent,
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

/// What happened to one individual during one call to
/// [`advance_individual_one_tick`] — enough for a caller to update its
/// own bookkeeping (migration counters, death counters, etc.) without
/// this crate needing to own that bookkeeping itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    pub alive: bool,
    pub migrated: bool,
}

/// Looks up a region's runtime state. Every caller of this function
/// is operating on `individual.region` (or a region already known to
/// equal it), which by this crate's documented invariant must always
/// have an entry in `regions` — so a missing entry here means the
/// caller broke that invariant, not a case this crate should recover
/// from silently.
fn region_runtime(regions: &HashMap<RegionId, RegionRuntime>, region_id: RegionId) -> &RegionRuntime {
    regions
        .get(&region_id)
        .expect("individual.region must have an entry in regions")
}

/// Mutable counterpart of [`region_runtime`], for the one step (biological
/// consequences) that needs to consume food from the region's grid.
fn region_runtime_mut(
    regions: &mut HashMap<RegionId, RegionRuntime>,
    region_id: RegionId,
) -> &mut RegionRuntime {
    regions
        .get_mut(&region_id)
        .expect("individual.region must have an entry in regions")
}

/// Resolves a `Move` action against the individual's current region:
/// moves within the region if legal there, or — if blocked only by
/// the region's edge — attempts a boundary crossing into the
/// neighbouring region in `direction`. Any other reason the in-region
/// move is illegal (not just "out of bounds"), a missing neighbour in
/// `layout`, a neighbour the caller doesn't hold an entry for, or a
/// boundary crossing that fails its own legality check all simply
/// leave the individual where it was — this mirrors the no-op
/// fallback the inlined version had before extraction. Returns
/// whether a cross-region migration happened.
fn resolve_movement(
    individual: &mut SimIndividual,
    direction: Direction,
    action: ActionIntent,
    regions: &HashMap<RegionId, RegionRuntime>,
    layout: &RegionGridLayout,
    boundary_config: &BoundaryConfig,
) -> bool {
    let source_region = individual.region;
    let eval = {
        let region = region_runtime(regions, source_region);
        evaluate_action(action, true, individual.position, &region.map)
    };
    match eval {
        Ok(new_position) => {
            individual.position = new_position;
            false
        }
        Err(ActionError::OutOfBounds) => {
            let Some(destination_region) = layout.neighbor(source_region, direction) else {
                return false;
            };
            let Some(destination) = regions.get(&destination_region) else {
                return false;
            };
            match attempt_boundary_crossing(
                layout,
                boundary_config,
                source_region,
                individual.position,
                direction,
                &destination.map,
            ) {
                Ok((new_region, new_position)) => {
                    individual.region = new_region;
                    individual.position = new_position;
                    true
                }
                Err(_) => false,
            }
        }
        Err(_) => false,
    }
}

/// Advances one individual through exactly one tick: sense, decide
/// (and complete the previous tick's on-policy learning step now that
/// this tick's observation/action are known), act (move/migrate or any
/// other primitive action, world-legality-checked), apply biological
/// consequences, compute reward, and either stage the next learning
/// step or close out a terminal (death) transition.
///
/// `regions` must contain at least `individual.region`; if a move
/// attempt crosses into a neighbour the caller doesn't have an entry
/// for, the crossing is simply not attempted (treated the same as "no
/// adjacent region") — this lets a caller with only one region on hand
/// (e.g. `region-node`, which doesn't yet drive cross-process
/// migration) safely reuse this function without migration ever
/// silently teleporting an individual into state the caller can't see.
pub fn advance_individual_one_tick(
    individual: &mut SimIndividual,
    regions: &mut HashMap<RegionId, RegionRuntime>,
    layout: &RegionGridLayout,
    boundary_config: &BoundaryConfig,
    metabolic_config: &MetabolicConfig,
    tick: u64,
) -> TickOutcome {
    if !individual.biology.is_alive() {
        return TickOutcome {
            alive: false,
            migrated: false,
        };
    }

    let observation = {
        let region = region_runtime(regions, individual.region);
        let forage_signal = region.food.nearest_within(
            individual.position.x,
            individual.position.y,
            FOOD_SENSING_RANGE,
        );
        let spatial_signal = spatial_memory_signal(individual.position, &individual.spatial_memory);
        sense(&individual.biology, forage_signal, spatial_signal)
    };
    let action = individual.brain.decide(&observation);

    if let Some(prev) = individual.pending.take() {
        individual.brain.learn(&Experience {
            observation: prev.observation,
            action: prev.action,
            reward: prev.reward,
            next_observation: observation,
            next_action: Some(action),
            terminal: false,
        });
    }

    let migrated = if let ActionKind::Move(direction) = action.kind {
        resolve_movement(
            individual,
            direction,
            action,
            regions,
            layout,
            boundary_config,
        )
    } else {
        false
    };

    let before = individual.biology;
    let consumed = {
        let region = region_runtime_mut(regions, individual.region);
        apply_tick_biology(
            &mut individual.biology,
            individual.traits.lifespan_ticks,
            action,
            individual.position,
            &mut region.food,
            metabolic_config,
        )
    };
    if consumed > 0.0 {
        individual.spatial_memory.remember(
            (individual.position.x as i32, individual.position.y as i32),
            consumed,
            tick,
        );
    }
    let after = individual.biology;

    let delta = BiologicalDelta::between(&before, &after);
    let reward = calculate_reward(&delta, &RewardWeights::default());

    if after.is_alive() {
        individual.pending = Some(Pending {
            observation,
            action,
            reward,
        });
    } else {
        individual.brain.learn(&Experience {
            observation,
            action,
            reward,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });
        individual.pending = None;
    }

    TickOutcome {
        alive: after.is_alive(),
        migrated,
    }
}

/// Deterministically generates a `FIXED`-mode founder population for
/// one region: `count` individuals, each with a fresh brain from
/// `brain_factory`, starting at the region's first passable tile.
pub fn generate_population(
    seed: u64,
    region_id: RegionId,
    count: u32,
    start: LocalPosition,
    brain_factory: impl Fn(u64) -> Box<dyn Brain>,
) -> Vec<SimIndividual> {
    biology::generate_founders(seed, region_id, count)
        .into_iter()
        .map(|founder| SimIndividual {
            id: founder.id,
            region: region_id,
            position: start,
            traits: founder.traits,
            biology: founder.biology,
            brain: brain_factory(seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15)),
            pending: None,
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use biology::Sex;
    use motor::Direction;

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
    fn hunted_kinds_restore_more_energy_per_unit_than_gathered_kinds() {
        assert!(
            energy_restored_per_unit_food(ResourceKind::Fish)
                > energy_restored_per_unit_food(ResourceKind::Vegetation)
        );
        assert!(
            energy_restored_per_unit_food(ResourceKind::AnimalBiomass)
                > energy_restored_per_unit_food(ResourceKind::Fruit)
        );
    }

    #[test]
    fn ingest_at_a_real_food_patch_restores_both_hunger_and_energy() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        bio.adjust_energy(-0.5).unwrap();
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            &MetabolicConfig::default(),
        );

        assert!(bio.hunger() < before.hunger());
        assert!(bio.energy() > before.energy());
    }

    #[test]
    fn ingest_with_no_food_patch_restores_neither_hunger_nor_energy() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let mut empty = ForagingGrid::generate(
            &region_map,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            50,
        );

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            LocalPosition { x: 0, y: 0 },
            &mut empty,
            &MetabolicConfig::default(),
        );

        assert!((bio.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs() < 1e-6);
    }

    #[test]
    fn generate_population_produces_the_requested_count_with_zero_acquired_knowledge() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(7, region_id);
        let start = first_passable_tile(&region_map);
        let population = generate_population(7, region_id, 20, start, |seed| {
            Box::new(brain_tabular::TabularBrain::with_defaults(seed))
        });
        assert_eq!(population.len(), 20);
        for ind in &population {
            assert_eq!(ind.position, start);
            assert!(ind.pending.is_none());
            assert_eq!(ind.spatial_memory.strongest(), None);
        }
    }

    #[test]
    fn advance_individual_one_tick_without_a_neighbor_entry_never_silently_migrates() {
        // An individual that reaches the region edge, with `regions`
        // only containing its own region (no neighbour entry at all —
        // the exact shape `region-node` has today), must never end up
        // with a different `region` id: the crossing must simply not
        // be attempted, not panic and not silently teleport it.
        struct AlwaysMoveEast;
        impl Brain for AlwaysMoveEast {
            fn decide(&mut self, _observation: &Observation) -> ActionIntent {
                ActionIntent {
                    kind: ActionKind::Move(Direction::East),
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

        let region_id = RegionId::new(0);
        let map = generate_region(3, region_id);
        let mut regions = HashMap::new();
        regions.insert(
            region_id,
            RegionRuntime {
                food: ForagingGrid::generate(&map, &ForagingConfig::default(), 3),
                map,
            },
        );
        let mut individual = SimIndividual {
            id: IndividualId::new(1),
            region: region_id,
            position: LocalPosition {
                x: REGION_SIZE - 1,
                y: 0,
            },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5,
            ),
            biology: BiologicalState::founder(Sex::Female),
            brain: Box::new(AlwaysMoveEast),
            pending: None,
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
        };

        for tick in 0..20 {
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &RegionGridLayout::default(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
            assert!(
                !outcome.migrated,
                "no neighbor entry exists, must never migrate"
            );
            assert_eq!(individual.region, region_id);
        }
    }
}
