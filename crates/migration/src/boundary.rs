//! Boundary-crossing legality: whether an individual standing at a
//! region's edge may physically cross into the neighbouring region, and
//! where it lands if so. The world decides this, never the brain —
//! mirrors `motor::evaluate_action`'s "the world enforces physical
//! legality" principle, extended across region boundaries.

use geography::{RegionMap, TerrainType, REGION_SIZE};
use identifiers::RegionId;
use motor::{Direction, LocalPosition};
use std::collections::HashSet;

/// How regions are laid out in the shared grid. Must stay consistent
/// with `geography`'s own (private) `LAYOUT_COLUMNS`/`region_origin`
/// indexing scheme — see `docs/mechanics/migration.md` for why this
/// crate re-derives adjacency from the same rule instead of geography
/// exposing a neighbor lookup itself (a documented integration point,
/// not an oversight).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionGridLayout {
    pub columns: u32,
    pub total_regions: u64,
}

impl Default for RegionGridLayout {
    /// Matches the fixed 6-region, 3-wide-by-2-tall world used
    /// throughout Phase A/B.
    fn default() -> Self {
        Self {
            columns: 3,
            total_regions: 6,
        }
    }
}

impl RegionGridLayout {
    /// The region adjacent to `region` in `direction`, if the grid has
    /// one. `None` means the true edge of the world in that direction —
    /// not a crossing failure, just nothing to cross into.
    pub fn neighbor(&self, region: RegionId, direction: Direction) -> Option<RegionId> {
        let index = region.value();
        let column = (index % self.columns as u64) as i64;
        let row = (index / self.columns as u64) as i64;
        let (delta_column, delta_row) = match direction {
            Direction::East => (1, 0),
            Direction::West => (-1, 0),
            Direction::South => (0, 1),
            Direction::North => (0, -1),
        };
        let new_column = column + delta_column;
        let new_row = row + delta_row;
        if new_column < 0 || new_column >= self.columns as i64 || new_row < 0 {
            return None;
        }
        let new_index = new_row as u64 * self.columns as u64 + new_column as u64;
        if new_index >= self.total_regions {
            return None;
        }
        Some(RegionId::new(new_index))
    }
}

/// Anything `attempt_boundary_crossing` can consult for "what land-
/// adjacent region sits across this edge" — implemented by the legacy
/// grid math above (kept only as the equivalence baseline
/// `migration::topology::WorldTopology::flat_six_region_grid`'s own
/// doc comment/tests check themselves against, per
/// SPEC-world-topology-and-seafaring.md's Deployment Scope) and by the
/// real `WorldTopology` every live caller now uses instead
/// (SPEC-world-topology-and-seafaring.md Decision 1). This trait is
/// the entire mechanism by which `attempt_boundary_crossing`'s own
/// terrain/edge legality logic below stays completely unchanged while
/// its adjacency *source* moves from grid math to explicit data —
/// nothing else in this function needed to know which backs it.
pub trait LandAdjacency {
    fn neighbor(&self, region: RegionId, direction: Direction) -> Option<RegionId>;
}

impl LandAdjacency for RegionGridLayout {
    fn neighbor(&self, region: RegionId, direction: Direction) -> Option<RegionId> {
        RegionGridLayout::neighbor(self, region, direction)
    }
}

/// Which terrain types a crossing may not land on. Defaults match
/// `motor::MotorConfig`'s default (deep ocean and mountains) — the
/// knob to change which terrain blocks a *boundary* crossing
/// specifically (e.g. to allow crossing onto shallow water once a
/// wading mechanic exists) without touching in-region movement rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundaryConfig {
    pub impassable_terrain: HashSet<TerrainType>,
}

impl Default for BoundaryConfig {
    fn default() -> Self {
        Self {
            impassable_terrain: [TerrainType::DeepOcean, TerrainType::Mountain].into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BoundaryError {
    #[error("not standing at the region edge this direction would cross")]
    NotAtEdge,
    #[error("no adjacent region exists in that direction")]
    NoAdjacentRegion,
    #[error("destination terrain at the crossing point is impassable")]
    ImpassableDestination,
}

/// Where crossing `direction` from `position` in `source_region` would
/// land, if the crossing is geographically valid. Requires the caller
/// to already have `destination_map` (the neighbouring region's
/// generated terrain) on hand — this function only judges legality, it
/// doesn't fetch or generate anything.
pub fn attempt_boundary_crossing<L: LandAdjacency>(
    layout: &L,
    config: &BoundaryConfig,
    source_region: RegionId,
    position: LocalPosition,
    direction: Direction,
    destination_map: &RegionMap,
) -> Result<(RegionId, LocalPosition), BoundaryError> {
    let at_edge = match direction {
        Direction::West => position.x == 0,
        Direction::East => position.x == REGION_SIZE - 1,
        Direction::North => position.y == 0,
        Direction::South => position.y == REGION_SIZE - 1,
    };
    if !at_edge {
        return Err(BoundaryError::NotAtEdge);
    }

    let destination_region = layout
        .neighbor(source_region, direction)
        .ok_or(BoundaryError::NoAdjacentRegion)?;

    let wrapped = match direction {
        Direction::West => LocalPosition {
            x: REGION_SIZE - 1,
            y: position.y,
        },
        Direction::East => LocalPosition {
            x: 0,
            y: position.y,
        },
        Direction::North => LocalPosition {
            x: position.x,
            y: REGION_SIZE - 1,
        },
        Direction::South => LocalPosition {
            x: position.x,
            y: 0,
        },
    };

    let tile = destination_map.tile_at(wrapped.x, wrapped.y);
    if config.impassable_terrain.contains(&tile.terrain) {
        return Err(BoundaryError::ImpassableDestination);
    }

    Ok((destination_region, wrapped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use geography::generate_region;

    #[test]
    fn region_0_and_region_1_are_east_west_neighbors_in_the_default_layout() {
        let layout = RegionGridLayout::default();
        assert_eq!(
            layout.neighbor(RegionId::new(0), Direction::East),
            Some(RegionId::new(1))
        );
        assert_eq!(
            layout.neighbor(RegionId::new(1), Direction::West),
            Some(RegionId::new(0))
        );
    }

    #[test]
    fn region_0_and_region_3_are_north_south_neighbors_in_the_default_layout() {
        let layout = RegionGridLayout::default();
        assert_eq!(
            layout.neighbor(RegionId::new(0), Direction::South),
            Some(RegionId::new(3))
        );
        assert_eq!(
            layout.neighbor(RegionId::new(3), Direction::North),
            Some(RegionId::new(0))
        );
    }

    #[test]
    fn the_rightmost_column_has_no_eastward_neighbor() {
        let layout = RegionGridLayout::default();
        // Region 2 is at column 2 of 3 (0-indexed), the grid's east edge.
        assert_eq!(layout.neighbor(RegionId::new(2), Direction::East), None);
    }

    #[test]
    fn the_bottom_row_has_no_southward_neighbor() {
        let layout = RegionGridLayout::default();
        // Region 5 is the last of 6 regions in a 3-wide grid: row 1 (the
        // bottom row), so a southward step would fall off the grid.
        assert_eq!(layout.neighbor(RegionId::new(5), Direction::South), None);
    }

    #[test]
    fn neighbor_computation_matches_geography_region_origin_adjacency() {
        // Cross-check against geography's own ground truth rather than
        // just this module's internal consistency: region 0's computed
        // east neighbor's origin must actually be one region-width to
        // the right of region 0's origin.
        let layout = RegionGridLayout::default();
        let neighbor = layout
            .neighbor(RegionId::new(0), Direction::East)
            .expect("region 0 has an east neighbor");
        let origin_0 = geography::region_origin(RegionId::new(0));
        let origin_neighbor = geography::region_origin(neighbor);
        assert_eq!(
            origin_neighbor.x,
            origin_0.x + geography::REGION_SIZE as i64
        );
        assert_eq!(origin_neighbor.y, origin_0.y);
    }

    #[test]
    fn crossing_from_a_non_edge_position_is_rejected() {
        let destination = generate_region(1, RegionId::new(1));
        let result = attempt_boundary_crossing(
            &RegionGridLayout::default(),
            &BoundaryConfig::default(),
            RegionId::new(0),
            LocalPosition { x: 10, y: 10 }, // nowhere near any edge
            Direction::East,
            &destination,
        );
        assert_eq!(result, Err(BoundaryError::NotAtEdge));
    }

    #[test]
    fn crossing_toward_the_true_edge_of_the_world_is_rejected() {
        let destination = generate_region(1, RegionId::new(99)); // irrelevant, no neighbor exists anyway
        let result = attempt_boundary_crossing(
            &RegionGridLayout::default(),
            &BoundaryConfig::default(),
            RegionId::new(2), // rightmost column, no east neighbor
            LocalPosition {
                x: REGION_SIZE - 1,
                y: 5,
            },
            Direction::East,
            &destination,
        );
        assert_eq!(result, Err(BoundaryError::NoAdjacentRegion));
    }

    #[test]
    fn crossing_onto_impassable_destination_terrain_is_rejected() {
        let destination = generate_region(1, RegionId::new(1));
        // Find a y where the destination's leftmost column (x=0, where
        // an eastward crossing from region 0 would land) is impassable;
        // skip the test if this particular seed/region has none.
        let Some(y) = (0..REGION_SIZE).find(|&y| !destination.tile_at(0, y).terrain.is_passable())
        else {
            return;
        };
        let result = attempt_boundary_crossing(
            &RegionGridLayout::default(),
            &BoundaryConfig::default(),
            RegionId::new(0),
            LocalPosition {
                x: REGION_SIZE - 1,
                y,
            },
            Direction::East,
            &destination,
        );
        assert_eq!(result, Err(BoundaryError::ImpassableDestination));
    }

    #[test]
    fn a_valid_crossing_lands_at_the_wrapped_position_in_the_destination_region() {
        let destination = generate_region(1, RegionId::new(1));
        // Find a y where the landing tile is passable, so the crossing
        // actually succeeds.
        let y = (0..REGION_SIZE)
            .find(|&y| destination.tile_at(0, y).terrain.is_passable())
            .expect("a generated region should have at least one passable tile at x=0");
        let result = attempt_boundary_crossing(
            &RegionGridLayout::default(),
            &BoundaryConfig::default(),
            RegionId::new(0),
            LocalPosition {
                x: REGION_SIZE - 1,
                y,
            },
            Direction::East,
            &destination,
        );
        assert_eq!(result, Ok((RegionId::new(1), LocalPosition { x: 0, y })));
    }

    #[test]
    fn a_custom_boundary_config_can_permit_a_crossing_the_default_forbids() {
        let destination = generate_region(1, RegionId::new(1));
        let Some(y) = (0..REGION_SIZE).find(|&y| !destination.tile_at(0, y).terrain.is_passable())
        else {
            return;
        };
        let permissive = BoundaryConfig {
            impassable_terrain: HashSet::new(),
        };
        let result = attempt_boundary_crossing(
            &RegionGridLayout::default(),
            &permissive,
            RegionId::new(0),
            LocalPosition {
                x: REGION_SIZE - 1,
                y,
            },
            Direction::East,
            &destination,
        );
        assert!(
            result.is_ok(),
            "an empty impassable set must be a real, live knob"
        );
    }
}
