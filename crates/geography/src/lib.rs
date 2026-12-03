//! Tile-based geography for Genesis regions: global coordinates and seeded
//! procedural terrain generation with boundaries that stay physically
//! continuous across adjacent regions (tiles are a pure function of a
//! shared global coordinate space, not independently regenerated per
//! region).

mod noise;
mod terrain;

use identifiers::RegionId;
pub use terrain::{classify, classify_with, TerrainThresholds, TerrainType};

/// How many tiles apart the underlying noise field's lattice points are
/// for each physical channel. Larger = smoother/lower-frequency terrain
/// (fewer, larger features); smaller = rougher/higher-frequency terrain.
/// This is the knob for "terrain roughness".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseConfig {
    pub elevation_cell_size: i64,
    pub temperature_cell_size: i64,
    pub moisture_cell_size: i64,
}

impl Default for NoiseConfig {
    fn default() -> Self {
        Self {
            elevation_cell_size: 16,
            temperature_cell_size: 32,
            moisture_cell_size: 20,
        }
    }
}

/// Side length, in tiles, of a single region's square map.
pub const REGION_SIZE: u32 = 64;

/// How many region slots wide the shared world grid is. Six regions lay
/// out as a 3x2 grid; this is an internal layout detail, not a claim
/// about the final world shape.
const LAYOUT_COLUMNS: u32 = 3;

/// A tile's position in the single coordinate space shared by every
/// region, so adjacency across region boundaries is just coordinate
/// adjacency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct GlobalPosition {
    pub x: i64,
    pub y: i64,
}

/// One tile's physical state.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tile {
    pub position: GlobalPosition,
    pub terrain: TerrainType,
    /// Normalized 0.0..=1.0.
    pub elevation: f32,
    /// Normalized 0.0..=1.0.
    pub temperature: f32,
    /// Normalized 0.0..=1.0.
    pub moisture: f32,
}

/// Where a region's local (0,0) tile sits in the shared global grid.
pub fn region_origin(region: RegionId) -> GlobalPosition {
    let index = region.value();
    let column = index % LAYOUT_COLUMNS as u64;
    let row = index / LAYOUT_COLUMNS as u64;
    GlobalPosition {
        x: column as i64 * REGION_SIZE as i64,
        y: row as i64 * REGION_SIZE as i64,
    }
}

/// Half a region's width — the real visual gap this function leaves
/// between landmasses, standing in for open water. Arbitrary but
/// large enough to read clearly as "not adjacent" against
/// `REGION_SIZE`-wide regions, same "placeholder, not calibrated"
/// status every other visual/gameplay constant in this project
/// carries.
const DIAGRAM_WATER_GAP: i64 = REGION_SIZE as i64 / 2;

/// Where a region's local (0,0) tile sits for `migration::WorldTopology::
/// diagram_reference()`'s continent/island world — the sibling of
/// [`region_origin`] for that topology instead of the flat six-region
/// grid. Regions `0..=9` only (`A..=J`); panics on anything else, the
/// same "fail loud, don't guess" discipline `region-node`'s own
/// `--topology` flag already uses for an unrecognized name.
///
/// Hand-placed, not computed from `WorldTopology`'s own edge data —
/// `WorldTopology` only knows *adjacency* (who's next to whom), not
/// *position* (where things sit relative to each other on a 2D map),
/// and deriving one from the other is a real graph-layout problem this
/// function deliberately doesn't attempt to solve generally. These
/// coordinates are a direct, readable encoding of the diagram's own
/// rough layout: the founding continent (A-B-C) top-left, the second
/// island (D-E) top-right with a real gap after C, the remote island
/// (F) below and between them, the G-H-I group below that, and J
/// further right again — matching
/// `migration::WorldTopology::diagram_reference`'s own land/water edge
/// comments region-for-region. Within a landmass, regions are placed
/// with zero gap (directly tile-adjacent, matching their real land
/// edge); between landmasses, [`DIAGRAM_WATER_GAP`] separates them.
pub fn diagram_region_origin(region: RegionId) -> GlobalPosition {
    let size = REGION_SIZE as i64;
    let gap = DIAGRAM_WATER_GAP;
    // Explicit (x, y) in tile units, not derived from a uniform
    // column/row formula — adjacent-within-landmass regions are
    // exactly `size` tiles apart (zero gap, a real shared land edge);
    // regions in different landmasses are `size + gap` apart (a real
    // visual water gap). No formula captures both spacings uniformly,
    // so each region's position is spelled out directly instead.
    let (x, y) = match region.value() {
        0 => (0, 0),                   // A
        1 => (size, 0),                // B
        2 => (2 * size, 0),            // C
        3 => (3 * size + gap, 0),      // D (gap after C)
        4 => (4 * size + gap, 0),      // E
        5 => (2 * size, size + gap),   // F (below the continent, gap row)
        6 => (0, 2 * size + 2 * gap),  // G (below F, gap row)
        7 => (size, 2 * size + 2 * gap),       // H
        8 => (2 * size, 2 * size + 2 * gap),   // I
        9 => (3 * size + gap, 2 * size + 2 * gap), // J (gap after I)
        other => panic!("diagram_region_origin: unknown region {other} (expected 0..=9)"),
    };
    GlobalPosition { x, y }
}

/// A fully generated region: `REGION_SIZE * REGION_SIZE` tiles, row-major
/// by local (x, y).
#[derive(Debug, Clone, PartialEq)]
pub struct RegionMap {
    pub region: RegionId,
    tiles: Vec<Tile>,
}

impl RegionMap {
    pub fn tile_at(&self, local_x: u32, local_y: u32) -> &Tile {
        assert!(local_x < REGION_SIZE && local_y < REGION_SIZE);
        &self.tiles[(local_y * REGION_SIZE + local_x) as usize]
    }
}

/// Deterministically generate a region's terrain from a world seed,
/// using the default noise and terrain-classification configuration.
/// Equivalent to
/// `generate_region_with(seed, region, &NoiseConfig::default(), &TerrainThresholds::default())`.
pub fn generate_region(seed: u64, region: RegionId) -> RegionMap {
    generate_region_with(
        seed,
        region,
        &NoiseConfig::default(),
        &TerrainThresholds::default(),
    )
}

/// Deterministically generate a region's terrain from a world seed,
/// using an explicit noise/threshold configuration. The same
/// `(seed, region, noise, thresholds)` always produces identical tiles,
/// and adjacent regions' shared boundary stays continuous because every
/// tile samples the same global noise field rather than an
/// independently-seeded local one.
pub fn generate_region_with(
    seed: u64,
    region: RegionId,
    noise: &NoiseConfig,
    thresholds: &TerrainThresholds,
) -> RegionMap {
    let origin = region_origin(region);
    let mut tiles = Vec::with_capacity((REGION_SIZE * REGION_SIZE) as usize);
    for local_y in 0..REGION_SIZE {
        for local_x in 0..REGION_SIZE {
            let position = GlobalPosition {
                x: origin.x + local_x as i64,
                y: origin.y + local_y as i64,
            };
            let elevation =
                noise::value_noise(seed, 0, position.x, position.y, noise.elevation_cell_size);
            let temperature =
                noise::value_noise(seed, 1, position.x, position.y, noise.temperature_cell_size);
            let moisture =
                noise::value_noise(seed, 2, position.x, position.y, noise.moisture_cell_size);
            tiles.push(Tile {
                position,
                terrain: terrain::classify_with(elevation, temperature, moisture, thresholds),
                elevation,
                temperature,
                moisture,
            });
        }
    }
    RegionMap { region, tiles }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_produces_identical_terrain_on_repeated_generation() {
        let a = generate_region(42, RegionId::new(0));
        let b = generate_region(42, RegionId::new(0));
        assert_eq!(a, b);
    }

    #[test]
    fn different_seeds_produce_different_terrain() {
        // Negative-style check: catches a generator that ignores the seed
        // entirely (e.g. a stub that always returns the same constant map).
        let a = generate_region(42, RegionId::new(0));
        let b = generate_region(43, RegionId::new(0));
        assert_ne!(a, b, "changing the seed must change the generated terrain");
    }

    #[test]
    fn adjacent_regions_boundary_tiles_are_geographically_compatible() {
        // Region 0 sits at grid column 0, region 1 at grid column 1 (per
        // LAYOUT_COLUMNS = 3), so region 0's rightmost column (local_x =
        // REGION_SIZE - 1) is immediately adjacent, in global coordinates,
        // to region 1's leftmost column (local_x = 0).
        let left = generate_region(7, RegionId::new(0));
        let right = generate_region(7, RegionId::new(1));

        let mut max_elevation_delta: f32 = 0.0;
        for local_y in 0..REGION_SIZE {
            let left_edge = left.tile_at(REGION_SIZE - 1, local_y);
            let right_edge = right.tile_at(0, local_y);
            assert_eq!(
                left_edge.position.x + 1,
                right_edge.position.x,
                "these tiles must be adjacent in global coordinates"
            );
            assert_eq!(left_edge.position.y, right_edge.position.y);
            max_elevation_delta =
                max_elevation_delta.max((left_edge.elevation - right_edge.elevation).abs());
        }

        // A one-tile step across a smooth noise field should never jump
        // wildly; a hard seam (independently-seeded regions) would show up
        // as deltas comparable to the field's full 0..1 range.
        assert!(
            max_elevation_delta < 0.25,
            "boundary elevation delta {max_elevation_delta} is too large for a continuous field"
        );
    }

    #[test]
    fn generate_region_with_default_config_matches_the_plain_generate_region_function() {
        let a = generate_region(99, RegionId::new(0));
        let b = generate_region_with(
            99,
            RegionId::new(0),
            &NoiseConfig::default(),
            &TerrainThresholds::default(),
        );
        assert_eq!(
            a, b,
            "the config-struct refactor must not change default behavior"
        );
    }

    #[test]
    fn a_smaller_noise_cell_size_produces_rougher_higher_frequency_terrain() {
        // "Rougher" here means: more elevation variance between adjacent
        // tiles. A tiny cell size should visibly increase that variance
        // relative to the default, proving the knob actually does
        // something rather than being plumbed through and ignored.
        let rough = NoiseConfig {
            elevation_cell_size: 2,
            ..NoiseConfig::default()
        };
        let smooth = generate_region_with(
            5,
            RegionId::new(0),
            &NoiseConfig::default(),
            &TerrainThresholds::default(),
        );
        let rougher =
            generate_region_with(5, RegionId::new(0), &rough, &TerrainThresholds::default());

        let step_variance = |map: &RegionMap| -> f32 {
            let mut total = 0.0;
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE - 1 {
                    total += (map.tile_at(x, y).elevation - map.tile_at(x + 1, y).elevation).abs();
                }
            }
            total
        };

        assert!(
            step_variance(&rougher) > step_variance(&smooth),
            "a smaller cell size must produce more tile-to-tile elevation variance"
        );
    }

    #[test]
    fn region_origin_lays_out_six_regions_on_a_three_by_two_grid() {
        assert_eq!(
            region_origin(RegionId::new(0)),
            GlobalPosition { x: 0, y: 0 }
        );
        assert_eq!(
            region_origin(RegionId::new(2)),
            GlobalPosition {
                x: 2 * REGION_SIZE as i64,
                y: 0
            }
        );
        assert_eq!(
            region_origin(RegionId::new(3)),
            GlobalPosition {
                x: 0,
                y: REGION_SIZE as i64
            }
        );
    }

    #[test]
    fn diagram_region_origin_places_within_landmass_regions_exactly_region_size_apart() {
        let a = diagram_region_origin(RegionId::new(0));
        let b = diagram_region_origin(RegionId::new(1));
        let c = diagram_region_origin(RegionId::new(2));
        assert_eq!(b.x - a.x, REGION_SIZE as i64);
        assert_eq!(c.x - b.x, REGION_SIZE as i64);
        assert_eq!(a.y, b.y);
        assert_eq!(b.y, c.y);
    }

    #[test]
    fn diagram_region_origin_leaves_a_real_gap_between_landmasses() {
        let c = diagram_region_origin(RegionId::new(2));
        let d = diagram_region_origin(RegionId::new(3));
        assert!(
            d.x - (c.x + REGION_SIZE as i64) > 0,
            "C and D are in different landmasses (a real water route) \
             and must not be tile-adjacent on the map"
        );
    }

    #[test]
    #[should_panic(expected = "unknown region")]
    fn diagram_region_origin_panics_on_a_region_outside_the_diagram() {
        diagram_region_origin(RegionId::new(10));
    }
}
