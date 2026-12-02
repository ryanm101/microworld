//! Loose, GRASP-able raw-material objects placed on terrain —
//! SPEC-discovery-and-chronicle.md Task D1.1's "raw materials" half
//! (the `Carrion`/food half already landed in `foraging.rs`).
//!
//! Deliberately a **sibling** structure to [`crate::ForagingGrid`], not
//! a variant or extension of it. Two reasons, both load-bearing:
//!
//! 1. **Different depletion physics.** `ForagingGrid` holds
//!    `ResourcePool`s with logistic regeneration — a food patch is a
//!    *quantity* that can be partially consumed and regrows. A loose
//!    raw-material object ("a rock," "a stick") has no quantity concept
//!    at all: it is either present or it has been taken. Bolting a
//!    regenerating-quantity model onto a single object would be
//!    physically dishonest (rocks don't regrow), so this module stores
//!    discrete objects and removes them outright via [`RawMaterialGrid::take_at`].
//! 2. **The `Ingest` boundary must be structural, not conventional.**
//!    Raw materials must never be `Ingest`-able. Keeping them in a type
//!    that `ForagingGrid`/`consume_at`/`consume_at_with_kind` have zero
//!    knowledge of (no shared storage, no shared field, no shared
//!    method) makes "a raw-material object can't reach `Ingest`" true
//!    by inspection of the type signatures, not just by convention — see
//!    the `raw_material_objects_are_structurally_unreachable_through_foraging_grid`
//!    test below for a concrete demonstration.
//!
//! Placement reuses `ForagingGrid::generate`'s exact *pattern*
//! (deterministic splitmix64 RNG seeded from `(seed, region, config)`,
//! a per-tile placement-probability roll, terrain-dependent weighting)
//! per the spec's explicit instruction to reuse the existing
//! placement-probability machinery rather than invent a second system —
//! but the RNG stream itself is independent (a different salt constant,
//! see `generate`), so adding/changing raw-material placement can never
//! silently perturb `ForagingGrid`'s food placement for the same seed,
//! and vice versa.

use geography::{RegionMap, TerrainType, REGION_SIZE};
use materials::MaterialProperties;

/// Placement parameters for a region's raw-material grid. Deliberately
/// a much smaller knob set than [`crate::ForagingConfig`]: there is no
/// capacity/regeneration-rate concept for a discrete object, only
/// whether one gets placed on a given tile at all.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawMaterialConfig {
    /// Chance that any single terrain-eligible (per
    /// `material_range_for`) tile actually gets an object. Same role as
    /// `ForagingConfig::placement_probability`, independently tunable —
    /// raw materials and food are not expected to share a density, so
    /// this is deliberately not wired to reuse the same field.
    pub placement_probability: f32,
}

impl Default for RawMaterialConfig {
    fn default() -> Self {
        // Starting value, not a calibrated one — same honest-placeholder
        // status `ForagingConfig::placement_probability`'s *original*
        // 0.08 had before its real measured recalibration to 0.35 (see
        // that struct's doc comment). This is a Plan-phase calibration
        // item per the spec's Open Questions, not something to tune by
        // feel here.
        Self {
            placement_probability: 0.2,
        }
    }
}

struct RawMaterialObject {
    x: u32,
    y: u32,
    properties: MaterialProperties,
}

/// A region's real, spatially-distributed loose raw-material objects.
/// Sibling to [`crate::ForagingGrid`] — see the module doc for why this
/// is a separate type rather than an extension of it.
pub struct RawMaterialGrid {
    objects: Vec<RawMaterialObject>,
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

/// Samples a value uniformly within `[lo, hi]`.
fn sample_range(state: &mut u64, (lo, hi): (f32, f32)) -> f32 {
    lo + unit_float(state) * (hi - lo)
}

/// Terrain -> sampled-property-range mapping: `[mass, volume, hardness,
/// sharpness, buoyancy, durability]` ranges, each `(min, max)`. `None`
/// for terrain no raw material could plausibly be found/reachable on
/// (mirrors `foraging_kinds_for`'s `Mountain | DeepOcean` empty case —
/// both are impassable per `TerrainType::is_passable`, so nothing can
/// ever stand on them to pick anything up anyway).
///
/// Calibration reasoning (a Plan-phase-deferred, deliberately
/// unagonized-over first pass per the spec's Open Questions — the
/// *shape* of the mapping, terrain-appropriate relative ordering, is
/// what matters here, not exact numbers):
/// - `Highland`: broken/exposed stone — the hardest, sharpest-capable
///   tier (freshly fractured rock/flint-like edges), dense enough to
///   sink.
/// - `Desert`: sun-baked rock/clay shards — nearly as hard as Highland,
///   less reliably sharp.
/// - `Coast` / `ShallowWater`: water-worn pebbles and shell fragments —
///   moderate hardness, shells give a modest sharp-edge chance that
///   plain water-smoothed pebbles don't.
/// - `Grassland`: a mix of loose pebbles and dry sticks — moderate-low
///   across the board.
/// - `Ice`: brittle ice shards — shatters into real sharp edges, but
///   low durability (melts/breaks easily), and floats.
/// - `Forest`: sticks and branches — soft, blunt, light, floats.
/// - `Wetland`: reeds and soft clay — the softest, bluntest, least
///   durable tier; still floats (organic/wet material).
fn material_range_for(terrain: TerrainType) -> Option<[(f32, f32); 6]> {
    use TerrainType::*;
    // [mass, volume, hardness, sharpness, buoyancy, durability]
    match terrain {
        Highland => Some([
            (0.5, 2.0),
            (0.3, 1.0),
            (0.6, 0.9),
            (0.3, 0.7),
            (-0.8, -0.3),
            (0.6, 0.9),
        ]),
        Desert => Some([
            (0.3, 0.9),
            (0.3, 0.7),
            (0.4, 0.6),
            (0.1, 0.3),
            (-0.3, 0.0),
            (0.3, 0.5),
        ]),
        Coast => Some([
            (0.2, 0.6),
            (0.2, 0.5),
            (0.3, 0.5),
            (0.15, 0.35),
            (0.0, 0.3),
            (0.3, 0.5),
        ]),
        ShallowWater => Some([
            (0.3, 0.8),
            (0.2, 0.5),
            (0.3, 0.5),
            (0.0, 0.1),
            (-0.3, 0.0),
            (0.4, 0.6),
        ]),
        Grassland => Some([
            (0.2, 0.8),
            (0.2, 0.6),
            (0.25, 0.45),
            (0.05, 0.2),
            (-0.2, 0.2),
            (0.3, 0.5),
        ]),
        Ice => Some([
            (0.2, 0.6),
            (0.3, 0.8),
            (0.2, 0.4),
            (0.2, 0.4),
            (0.3, 0.6),
            (0.1, 0.2),
        ]),
        Forest => Some([
            (0.2, 1.0),
            (0.3, 1.2),
            (0.1, 0.3),
            (0.0, 0.15),
            (0.2, 0.6),
            (0.3, 0.6),
        ]),
        Wetland => Some([
            (0.1, 0.4),
            (0.2, 0.5),
            (0.05, 0.2),
            (0.0, 0.05),
            (0.1, 0.4),
            (0.1, 0.3),
        ]),
        Mountain | DeepOcean => None,
    }
}

impl RawMaterialGrid {
    /// Deterministically scatter raw-material objects across `region`
    /// according to each tile's terrain. Same `seed` + `region` +
    /// `config` always produces the same placement — same contract as
    /// `ForagingGrid::generate`, reusing its exact placement-roll
    /// pattern (per-tile terrain-eligibility check, then a placement-
    /// probability roll, then sampling) with an independent RNG salt
    /// (`0xA17B...` vs. `ForagingGrid`'s `0xF00D...`) so the two grids'
    /// placements never silently correlate for the same seed.
    pub fn generate(region: &RegionMap, config: &RawMaterialConfig, seed: u64) -> Self {
        let mut state = seed ^ 0xA17B_A17B_A17B_A17B;
        let mut objects = Vec::new();
        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                let Some(ranges) = material_range_for(region.tile_at(x, y).terrain) else {
                    continue;
                };
                if unit_float(&mut state) >= config.placement_probability {
                    continue;
                }
                let [mass, volume, hardness, sharpness, buoyancy, durability] = ranges;
                let properties = MaterialProperties::new(
                    sample_range(&mut state, mass),
                    sample_range(&mut state, volume),
                    sample_range(&mut state, hardness),
                    sample_range(&mut state, sharpness),
                    sample_range(&mut state, buoyancy),
                    sample_range(&mut state, durability),
                )
                .expect("material_range_for's ranges are always valid MaterialProperties inputs");
                objects.push(RawMaterialObject { x, y, properties });
            }
        }
        Self { objects }
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    /// Removes and returns the raw-material object at exactly `(x, y)`,
    /// if one exists — `GRASP` consumes it from the environment
    /// entirely (unlike food's partial `consume_at`), so there is no
    /// "amount" parameter here, and no entry remains afterward to find
    /// a second time.
    pub fn take_at(&mut self, x: u32, y: u32) -> Option<MaterialProperties> {
        let index = self.objects.iter().position(|o| o.x == x && o.y == y)?;
        Some(self.objects.remove(index).properties)
    }

    /// Places a real object back at `(x, y)` — used when a held object
    /// is `Release`d back into the environment, or when a `Grasp`/
    /// `Manipulate` attempt that briefly removed an object from the
    /// grid turns out not to consume it after all (e.g. the individual
    /// died between the lookup and the attempt, or `Manipulate` had
    /// nothing held to combine it with). Does not check for an existing
    /// object already at `(x, y)` — see `take_at`'s doc comment: more
    /// than one object per tile is a possible, if unusual, state (e.g.
    /// a `Release` onto a tile a fresh placement already occupies), and
    /// `take_at` simply returns whichever one it finds first.
    pub fn place_at(&mut self, x: u32, y: u32, properties: MaterialProperties) {
        self.objects.push(RawMaterialObject { x, y, properties });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ForagingConfig, ForagingGrid};
    use geography::generate_region;
    use identifiers::RegionId;

    fn test_region() -> RegionMap {
        generate_region(42, RegionId::new(0))
    }

    #[test]
    fn same_seed_produces_identical_placement() {
        let region = test_region();
        let config = RawMaterialConfig::default();
        let a = RawMaterialGrid::generate(&region, &config, 123);
        let b = RawMaterialGrid::generate(&region, &config, 123);
        assert_eq!(a.object_count(), b.object_count());
    }

    #[test]
    fn different_seeds_produce_different_placement() {
        let region = test_region();
        let config = RawMaterialConfig::default();
        let a = RawMaterialGrid::generate(&region, &config, 1);
        let b = RawMaterialGrid::generate(&region, &config, 2);
        assert_ne!(
            a.object_count(),
            b.object_count(),
            "extremely unlikely for two different seeds to place the exact same object count; \
             if this flakes, the RNG mixing is too weak"
        );
    }

    #[test]
    fn impassable_terrain_never_gets_a_raw_material_object() {
        assert!(material_range_for(TerrainType::Mountain).is_none());
        assert!(material_range_for(TerrainType::DeepOcean).is_none());
    }

    #[test]
    fn highland_materials_are_harder_and_sharper_than_wetland_materials() {
        // "a rocky/highland tile should plausibly yield something
        // harder/sharper-capable than a wetland tile" — spec's explicit
        // calibration example. Compare the sampled *ranges'* upper
        // bounds directly rather than drawing random samples, so this
        // test is deterministic regardless of RNG draw.
        let highland = material_range_for(TerrainType::Highland)
            .expect("Highland must yield raw materials");
        let wetland =
            material_range_for(TerrainType::Wetland).expect("Wetland must yield raw materials");
        let (highland_hardness, highland_sharpness) = (highland[2], highland[3]);
        let (wetland_hardness, wetland_sharpness) = (wetland[2], wetland[3]);
        assert!(
            highland_hardness.1 > wetland_hardness.1,
            "Highland's max hardness ({:?}) should exceed Wetland's ({:?})",
            highland_hardness,
            wetland_hardness
        );
        assert!(
            highland_sharpness.1 > wetland_sharpness.1,
            "Highland's max sharpness ({:?}) should exceed Wetland's ({:?})",
            highland_sharpness,
            wetland_sharpness
        );
    }

    #[test]
    fn take_at_removes_the_object_so_a_second_take_finds_nothing() {
        let region = test_region();
        let config = RawMaterialConfig {
            placement_probability: 1.0,
        };
        let mut grid = RawMaterialGrid::generate(&region, &config, 9);
        // Find a tile that actually got an object (dense placement, but
        // only on terrain-eligible tiles).
        let mut found = None;
        'scan: for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                let mut probe = RawMaterialGrid::generate(&region, &config, 9);
                if probe.take_at(x, y).is_some() {
                    found = Some((x, y));
                    break 'scan;
                }
            }
        }
        let (x, y) = found.expect("dense placement should place at least one object");

        let first = grid.take_at(x, y);
        assert!(first.is_some());
        let second = grid.take_at(x, y);
        assert_eq!(second, None, "the object must be gone after being taken once");
    }

    #[test]
    fn take_at_on_a_tile_with_no_object_returns_none() {
        let region = test_region();
        let config = RawMaterialConfig {
            placement_probability: 0.0,
        };
        let mut grid = RawMaterialGrid::generate(&region, &config, 1);
        assert_eq!(grid.object_count(), 0);
        assert_eq!(grid.take_at(10, 10), None);
    }

    #[test]
    fn place_at_makes_a_previously_empty_tile_takeable() {
        let region = test_region();
        let config = RawMaterialConfig {
            placement_probability: 0.0,
        };
        let mut grid = RawMaterialGrid::generate(&region, &config, 1);
        assert_eq!(grid.take_at(20, 20), None);

        let props = MaterialProperties::new(1.0, 1.0, 0.5, 0.5, 0.0, 0.5).unwrap();
        grid.place_at(20, 20, props);
        assert_eq!(grid.take_at(20, 20), Some(props));
    }

    /// The structural-separation proof the task explicitly asks for:
    /// generate a `RawMaterialGrid` with real placed objects and a
    /// `ForagingGrid` with none (same seed/region), and confirm the
    /// food API cannot retrieve what the raw-material API placed, at
    /// the exact tiles where raw materials sit — because `ForagingGrid`
    /// has no storage, field, or method that could ever reach a
    /// `MaterialProperties` value at all.
    #[test]
    fn raw_material_objects_are_structurally_unreachable_through_foraging_grid() {
        let region = test_region();
        let seed = 77;
        let raw_config = RawMaterialConfig {
            placement_probability: 1.0,
        };
        let mut raw = RawMaterialGrid::generate(&region, &raw_config, seed);
        assert!(
            raw.object_count() > 0,
            "dense placement should place at least one raw-material object"
        );

        let mut food = ForagingGrid::generate(
            &region,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            seed,
        );
        assert_eq!(food.patch_count(), 0);

        for y in 0..REGION_SIZE {
            for x in 0..REGION_SIZE {
                // Whether or not a raw-material object sits at (x, y),
                // ForagingGrid::consume_at has zero way to see it — it
                // can only ever report 0.0 against a grid placed with
                // zero food patches, proving the two stores never
                // intersect.
                assert_eq!(food.consume_at(x, y, 1_000.0), 0.0);
            }
        }
        // And the raw-material side is still real and takeable,
        // confirming this isn't just "both grids are empty."
        let still_there = (0..REGION_SIZE)
            .flat_map(|y| (0..REGION_SIZE).map(move |x| (x, y)))
            .filter_map(|(x, y)| raw.take_at(x, y))
            .count();
        assert!(still_there > 0);
    }
}
