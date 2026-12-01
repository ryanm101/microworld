//! Terrain-aware, per-tile food placement — real hunter-gatherer
//! foraging instead of one shared pool for a whole region.
//!
//! SPEC-survival-learning.md §14.2: terrain affects resource
//! availability. §17: ecology. The resource *kind* mix available at a
//! tile depends on that tile's terrain (a Coast tile forages
//! differently than a Forest tile), so that geographically isolated
//! regions (different terrain mixes, per `geography`'s own generation)
//! can plausibly develop different foraging pressures — see
//! SPEC-survival-learning.md §16 on geographic isolation. This module
//! only builds the placement mechanic; validating that isolation
//! actually produces diverging populations is a separate, future
//! experiment.

use crate::{ResourceKind, ResourcePool};
use geography::{RegionMap, TerrainType, REGION_SIZE};

/// Which resource kinds plausibly occur on a given terrain, and a
/// relative abundance weight (higher = more likely to be the kind
/// chosen when a patch is placed there). This is the knob for
/// terrain-food coupling. Impassable terrain (`Mountain`, `DeepOcean`)
/// gets no food — nothing can ever reach it to forage anyway.
pub fn foraging_kinds_for(terrain: TerrainType) -> &'static [(ResourceKind, f32)] {
    use ResourceKind::*;
    use TerrainType::*;
    match terrain {
        Forest => &[(Fruit, 1.0), (Vegetation, 0.8), (AnimalBiomass, 0.4)],
        Grassland => &[(Vegetation, 1.0), (Roots, 0.6), (AnimalBiomass, 0.5)],
        Highland => &[(Roots, 0.7), (AnimalBiomass, 0.5)],
        Wetland => &[(FreshWater, 1.0), (Fish, 0.6), (Vegetation, 0.5)],
        Coast => &[(Fish, 1.0), (FreshWater, 0.3)],
        ShallowWater => &[(Fish, 0.9)],
        Desert => &[(Roots, 0.15)],
        Mountain | DeepOcean | Ice => &[],
    }
}

/// Placement/regrowth parameters for a region's foraging grid.
///
/// Regeneration rate is split by [`ResourceKind::is_hunted`]: gathered
/// patches (plants, water) regenerate slower; hunted patches (animal
/// biomass, fish) regenerate faster. This pairs with
/// `simulation_core::energy_restored_per_unit_food`, which gives hunted
/// kinds a higher per-unit energy payoff too — hunted kinds are already
/// the lower-weight/rarer choice on most terrain (see
/// `foraging_kinds_for`), so this is "rarer, but a bigger and faster-
/// recovering payoff when you do find it," not "strictly better with no
/// tradeoff."
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForagingConfig {
    pub patch_capacity: f32,
    pub gathering_regeneration_rate: f32,
    pub hunting_regeneration_rate: f32,
    /// Chance that any single food-bearing (per `foraging_kinds_for`)
    /// tile actually gets a patch. Lower = sparser, more realistic
    /// foraging; 1.0 would mean "food everywhere," defeating the point.
    ///
    /// 0.35, not the original 0.08: measured directly (not guessed) via
    /// a 10-seed, 2,500-tick sweep of a real 20-founder population —
    /// 0.08 produced ~12% overall survival (consistent with the live
    /// cluster going fully extinct), 0.25 ~73%, 0.35 ~76%, 0.40 ~82%,
    /// 0.50 ~85%. Diminishing returns set in well before 0.50, so 0.35
    /// keeps real scarcity (not "food everywhere") while fixing the
    /// actual sustainability problem, not just reducing it.
    pub placement_probability: f32,
}

impl Default for ForagingConfig {
    fn default() -> Self {
        Self {
            patch_capacity: 20.0,
            // Gathering stays at the original flat-config level — some
            // terrain (Desert) only ever offers gathering, never
            // hunting, so gathering must not get worse than before just
            // because hunting now exists as a bonus on top.
            gathering_regeneration_rate: 0.08,
            hunting_regeneration_rate: 0.16,
            placement_probability: 0.35,
        }
    }
}

struct FoodPatch {
    x: u32,
    y: u32,
    pool: ResourcePool,
}

/// What a forager within range can perceive about the nearest food
/// patch: relative direction and distance, and how abundant it
/// currently looks — never the patch's exact kind/quantity as a
/// semantic lookup, just enough to encode into a bounded sensory
/// channel (consistent with this project's non-omniscience rule).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ForageSignal {
    pub direction_x: f32,
    pub direction_y: f32,
    pub distance_fraction: f32,
    pub abundance_fraction: f32,
}

/// A region's real, spatially-distributed food: zero or more patches
/// at specific local tile coordinates, each a normal `ResourcePool`.
pub struct ForagingGrid {
    patches: Vec<FoodPatch>,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn unit_float(state: &mut u64) -> f32 {
    (splitmix64(state) % 1_000_000) as f32 / 1_000_000.0
}

impl ForagingGrid {
    /// Deterministically scatter food patches across `region` according
    /// to each tile's terrain. Same `seed` + `region` + `config` always
    /// produces the same placement.
    pub fn generate(region: &RegionMap, config: &ForagingConfig, seed: u64) -> Self {
        let mut state = seed ^ 0xF00D_F00D_F00D_F00D;
        let mut patches = Vec::new();
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                let kinds = foraging_kinds_for(region.tile_at(x, y).terrain);
                if kinds.is_empty() {
                    continue;
                }
                if unit_float(&mut state) >= config.placement_probability {
                    continue;
                }
                let total_weight: f32 = kinds.iter().map(|(_, w)| w).sum();
                let mut pick = unit_float(&mut state) * total_weight;
                let mut chosen = kinds[0].0;
                for (kind, weight) in kinds {
                    if pick < *weight {
                        chosen = *kind;
                        break;
                    }
                    pick -= weight;
                }
                let starting_fraction = 0.5 + unit_float(&mut state) * 0.5;
                let regeneration_rate = if chosen.is_hunted() {
                    config.hunting_regeneration_rate
                } else {
                    config.gathering_regeneration_rate
                };
                patches.push(FoodPatch {
                    x,
                    y,
                    pool: ResourcePool::new(
                        chosen,
                        config.patch_capacity * starting_fraction,
                        config.patch_capacity,
                        regeneration_rate,
                    ),
                });
            }
        }
        Self { patches }
    }

    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    /// Consume up to `amount` from the patch at exactly `(x, y)`.
    /// Returns 0.0 (not an error) if there is no patch there — a tile
    /// with no food simply yields nothing, matching this project's
    /// existing `ResourcePool::consume` semantics.
    pub fn consume_at(&mut self, x: u32, y: u32, amount: f32) -> f32 {
        self.consume_at_with_kind(x, y, amount).0
    }

    /// Same as [`consume_at`](Self::consume_at), but also reports which
    /// [`ResourceKind`] was consumed (`None` if nothing was there) —
    /// callers that need to apply a kind-dependent energy value (see
    /// `simulation_core::energy_restored_per_unit_food`) need this;
    /// callers that only care about the amount can keep using
    /// `consume_at`.
    pub fn consume_at_with_kind(&mut self, x: u32, y: u32, amount: f32) -> (f32, Option<ResourceKind>) {
        self.patches
            .iter_mut()
            .find(|p| p.x == x && p.y == y)
            .map(|p| (p.pool.consume(amount), Some(p.pool.kind)))
            .unwrap_or((0.0, None))
    }

    pub fn regenerate_all(&mut self) {
        for patch in &mut self.patches {
            patch.pool.regenerate();
        }
    }

    /// The nearest non-empty patch within `max_range` tiles of
    /// `(from_x, from_y)`, as a perceivable signal — `None` if nothing
    /// is close enough to sense.
    pub fn nearest_within(&self, from_x: u32, from_y: u32, max_range: u32) -> Option<ForageSignal> {
        self.patches
            .iter()
            .filter(|p| p.pool.quantity() > 0.0)
            .filter_map(|p| {
                let dx = p.x as i64 - from_x as i64;
                let dy = p.y as i64 - from_y as i64;
                let distance = ((dx * dx + dy * dy) as f32).sqrt();
                (distance <= max_range as f32).then_some((distance, dx, dy, p))
            })
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
            .map(|(distance, dx, dy, p)| {
                let (direction_x, direction_y) = if distance > 0.0 {
                    (dx as f32 / distance, dy as f32 / distance)
                } else {
                    (0.0, 0.0)
                };
                ForageSignal {
                    direction_x,
                    direction_y,
                    distance_fraction: (distance / max_range as f32).clamp(0.0, 1.0),
                    abundance_fraction: p.pool.quantity() / p.pool.capacity(),
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geography::generate_region;
    use identifiers::RegionId;

    fn test_region() -> RegionMap {
        generate_region(42, RegionId::new(0))
    }

    #[test]
    fn same_seed_produces_identical_placement() {
        let region = test_region();
        let config = ForagingConfig::default();
        let mut a = ForagingGrid::generate(&region, &config, 123);
        let mut b = ForagingGrid::generate(&region, &config, 123);
        assert_eq!(a.patch_count(), b.patch_count());
        // Same seed must agree on whether a patch exists at every tile
        // and, if so, its quantity — checked indirectly via a
        // non-mutating probe (consume 0.0, which reports but doesn't
        // change anything), so `a` and `b` can be reused across the
        // whole scan rather than regenerated per tile.
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                assert_eq!(a.consume_at(x, y, 0.0), b.consume_at(x, y, 0.0));
            }
        }
    }

    #[test]
    fn different_seeds_produce_different_placement() {
        let region = test_region();
        let config = ForagingConfig::default();
        let a = ForagingGrid::generate(&region, &config, 1);
        let b = ForagingGrid::generate(&region, &config, 2);
        assert_ne!(
            a.patch_count(),
            b.patch_count(),
            "extremely unlikely for two different seeds to place the exact same patch count; \
             if this flakes, the RNG mixing is too weak"
        );
    }

    #[test]
    fn impassable_terrain_never_gets_food() {
        assert!(foraging_kinds_for(TerrainType::Mountain).is_empty());
        assert!(foraging_kinds_for(TerrainType::DeepOcean).is_empty());
    }

    #[test]
    fn coast_forages_fish_not_fruit() {
        let kinds = foraging_kinds_for(TerrainType::Coast);
        assert!(kinds.iter().any(|(k, _)| *k == ResourceKind::Fish));
        assert!(!kinds.iter().any(|(k, _)| *k == ResourceKind::Fruit));
    }

    #[test]
    fn a_hunted_patch_regenerates_faster_than_a_gathered_one_at_an_identical_deficit() {
        let config = ForagingConfig {
            gathering_regeneration_rate: 0.06,
            hunting_regeneration_rate: 0.14,
            ..ForagingConfig::default()
        };
        let mut gathered = ResourcePool::new(ResourceKind::Vegetation, 5.0, config.patch_capacity, config.gathering_regeneration_rate);
        let mut hunted = ResourcePool::new(ResourceKind::Fish, 5.0, config.patch_capacity, config.hunting_regeneration_rate);
        gathered.regenerate();
        hunted.regenerate();
        assert!(
            hunted.quantity() > gathered.quantity(),
            "a hunted kind must recover faster from an identical deficit: gathered={}, hunted={}",
            gathered.quantity(),
            hunted.quantity()
        );
    }

    #[test]
    fn forest_forages_fruit_not_fish() {
        let kinds = foraging_kinds_for(TerrainType::Forest);
        assert!(kinds.iter().any(|(k, _)| *k == ResourceKind::Fruit));
        assert!(!kinds.iter().any(|(k, _)| *k == ResourceKind::Fish));
    }

    #[test]
    fn consuming_at_a_tile_with_no_patch_yields_nothing() {
        let region = test_region();
        let mut grid = ForagingGrid::generate(&region, &ForagingConfig::default(), 7);
        // Find a coordinate guaranteed empty: one with no patch at all
        // (there will always be far more empty tiles than patches at
        // placement_probability = 0.08).
        let mut found_empty = false;
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                if grid.consume_at(x, y, 0.0) == 0.0 {
                    // Could be "no patch" or "patch, zero quantity" —
                    // disambiguate by checking it stays zero even after
                    // a real-amount attempt and regeneration.
                    let consumed = grid.consume_at(x, y, 1_000.0);
                    if consumed == 0.0 {
                        found_empty = true;
                        break;
                    }
                }
            }
            if found_empty {
                break;
            }
        }
        assert!(found_empty, "expected at least one tile with no food patch");
    }

    #[test]
    fn nearest_within_returns_none_when_nothing_is_close_enough() {
        let region = test_region();
        let mut grid = ForagingGrid::generate(
            &region,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            1,
        );
        assert_eq!(grid.patch_count(), 0);
        assert_eq!(grid.nearest_within(10, 10, 5), None);
        // Regenerating/consuming an empty grid must not panic.
        grid.regenerate_all();
        assert_eq!(grid.consume_at(10, 10, 5.0), 0.0);
    }

    #[test]
    fn nearest_within_finds_a_placed_patch_and_reports_a_sane_signal() {
        let region = test_region();
        let config = ForagingConfig {
            placement_probability: 1.0, // force dense placement for this test
            ..ForagingConfig::default()
        };
        let grid = ForagingGrid::generate(&region, &config, 9);
        assert!(
            grid.patch_count() > 0,
            "dense placement should yield patches"
        );
        // Search outward from the center for a range that finds something.
        let signal = (1..REGION_SIZE).find_map(|range| grid.nearest_within(32, 32, range));
        let signal = signal.expect("a patch should be found within the full region radius");
        assert!((0.0..=1.0).contains(&signal.distance_fraction));
        assert!((0.0..=1.0).contains(&signal.abundance_fraction));
        assert!(signal.direction_x.is_finite() && signal.direction_y.is_finite());
    }

    #[test]
    fn repeated_consumption_without_regeneration_drives_a_patch_to_zero_and_it_stays_there() {
        let region = test_region();
        let config = ForagingConfig {
            placement_probability: 1.0,
            gathering_regeneration_rate: 0.0,
            hunting_regeneration_rate: 0.0,
            ..ForagingConfig::default()
        };
        let mut grid = ForagingGrid::generate(&region, &config, 3);
        // consume_at with 0.0 never tells us "patch exists with zero
        // quantity" vs "no patch" directly, so locate via nearest_within
        // from a corner instead.
        assert!(
            grid.nearest_within(0, 0, REGION_SIZE).is_some(),
            "dense placement should place at least one patch"
        );
        for _ in 0..50 {
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE {
                    grid.consume_at(x, y, 1_000.0);
                }
            }
            grid.regenerate_all();
        }
        assert_eq!(
            grid.nearest_within(0, 0, REGION_SIZE),
            None,
            "with zero regeneration, sustained total overconsumption must drive every patch to \
             zero and keep it there"
        );
    }
}
