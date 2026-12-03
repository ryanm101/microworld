//! Explicit region-adjacency graph: who is land-adjacent to whom
//! within a landmass, and which landmasses are reachable only by a
//! real maritime crossing (and at what distance) — replacing
//! `boundary::RegionGridLayout`'s uniform grid-math as the thing every
//! real tick-loop caller consults for "is there anywhere to go this
//! direction." See SPEC-world-topology-and-seafaring.md's Decision 1:
//! the live 6-region deployment's flat, fully-land-connected shape is
//! itself just one particular `WorldTopology` value
//! ([`WorldTopology::flat_six_region_grid`]), not a special case baked
//! into the type — the user's actual intended world (five landmasses
//! of very different sizes, joined only by water) is an equally
//! ordinary value of the same type
//! ([`WorldTopology::diagram_reference`]). Grid math could never
//! express the second shape; explicit data can express both.
//!
//! Land edges reuse `attempt_boundary_crossing`'s existing terrain/edge
//! legality completely unchanged (Decision 4) — this module only
//! supplies *whether a land edge exists at all*, via
//! [`crate::boundary::LandAdjacency`]. Water edges are a parallel
//! concept `attempt_boundary_crossing` never sees: they carry a real
//! `distance` that `simulation_core`'s maritime-crossing cost function
//! reads directly (Decision 2/3), not a legality predicate — crossing
//! a water edge is never "illegal," only (potentially) unaffordable.

use crate::boundary::{LandAdjacency, RegionGridLayout};
use identifiers::RegionId;
use motor::Direction;
use std::collections::HashMap;

const ALL_DIRECTIONS: [Direction; 4] = [
    Direction::North,
    Direction::South,
    Direction::East,
    Direction::West,
];

/// `Direction` has no `Hash` impl (nothing in `motor` has ever needed
/// one), so this module stores each region's handful of real edges
/// (at most 4) as a small linear-scanned `Vec` rather than pulling
/// `Direction: Hash` into a crate this spec doesn't otherwise need to
/// touch — a `HashMap`'s O(1) lookup buys nothing over a 4-entry linear
/// scan anyway.
fn opposite(direction: Direction) -> Direction {
    match direction {
        Direction::North => Direction::South,
        Direction::South => Direction::North,
        Direction::East => Direction::West,
        Direction::West => Direction::East,
    }
}

/// A real maritime route between two regions in different landmasses.
/// `distance` is this spec's own placeholder unit — nothing in this
/// codebase has ever measured a real-world distance for anything in
/// this simulation, so these are the same "plausible relative
/// ordering, not a perfectly calibrated magnitude" placeholder status
/// `ecology::raw_materials::material_range_for`'s own terrain ranges
/// already carry. What matters is that `simulation_core`'s cost
/// function reads it consistently: a bigger `distance` always costs
/// more real `energy` to cross, never a boolean "too far" cutoff
/// (Decision 2) — see [`WorldTopology::diagram_reference`]'s own doc
/// comment for the specific placeholder values chosen and why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterRoute {
    pub distance: f32,
}

/// Explicit, configurable region-adjacency graph. See this module's
/// own doc comment for why this replaces `RegionGridLayout`'s role as
/// the land-adjacency source for every real caller.
#[derive(Debug, Clone, Default)]
pub struct WorldTopology {
    land_edges: HashMap<RegionId, Vec<(Direction, RegionId)>>,
    water_edges: HashMap<RegionId, Vec<(Direction, RegionId, WaterRoute)>>,
}

impl WorldTopology {
    /// The land-adjacent region across `region`'s `direction` edge, if
    /// any — the exact role `RegionGridLayout::neighbor` played before
    /// this spec, now backed by explicit data instead of column/row
    /// arithmetic. `None` covers both "true edge of this landmass" and
    /// "a maritime route exists this direction instead" identically;
    /// a caller that cares about the distinction also checks
    /// [`water_neighbor`](Self::water_neighbor) — exactly how
    /// `simulation_core::resolve_movement` distinguishes "nothing here"
    /// from "a real crossing to attempt, land or water."
    pub fn neighbor(&self, region: RegionId, direction: Direction) -> Option<RegionId> {
        self.land_edges
            .get(&region)?
            .iter()
            .find(|(edge_direction, _)| *edge_direction == direction)
            .map(|(_, destination)| *destination)
    }

    /// The real maritime route across `region`'s `direction` edge, if
    /// one exists. `None` means either a land edge exists instead (see
    /// [`neighbor`](Self::neighbor)) or this is a true edge of the
    /// world in that direction — the same "nothing to cross into" case
    /// `migration::boundary`'s own module doc already describes for
    /// land, extended to water.
    pub fn water_neighbor(
        &self,
        region: RegionId,
        direction: Direction,
    ) -> Option<(RegionId, WaterRoute)> {
        self.water_edges
            .get(&region)?
            .iter()
            .find(|(edge_direction, _, _)| *edge_direction == direction)
            .map(|(_, destination, route)| (*destination, *route))
    }

    fn add_land_edge(&mut self, a: RegionId, direction: Direction, b: RegionId) {
        self.land_edges.entry(a).or_default().push((direction, b));
        self.land_edges
            .entry(b)
            .or_default()
            .push((opposite(direction), a));
    }

    fn add_water_edge(&mut self, a: RegionId, direction: Direction, b: RegionId, distance: f32) {
        self.water_edges
            .entry(a)
            .or_default()
            .push((direction, b, WaterRoute { distance }));
        self.water_edges
            .entry(b)
            .or_default()
            .push((opposite(direction), a, WaterRoute { distance }));
    }

    /// The live 6-region, 3-wide-by-2-tall deployment
    /// (`deployments/containers/compose.yaml`'s `region-1`..`region-6`)
    /// — every region fully land-adjacent to its grid neighbors, no
    /// water anywhere, exactly `RegionGridLayout::default()`'s existing
    /// shape. Built *from* that legacy grid math once, here, rather
    /// than by hand-copying coordinates, specifically so this value's
    /// adjacency answers are mechanically guaranteed identical to
    /// `RegionGridLayout::default()`'s own — see this module's tests
    /// for the direct region-by-region proof that the live deployment's
    /// real behavior is unaffected by the switch away from grid math
    /// (SPEC-world-topology-and-seafaring.md's Deployment Scope).
    pub fn flat_six_region_grid() -> Self {
        let legacy = RegionGridLayout::default();
        let mut topology = Self::default();
        for index in 0..legacy.total_regions {
            let region = RegionId::new(index);
            for direction in ALL_DIRECTIONS {
                if let Some(neighbor) = legacy.neighbor(region, direction) {
                    topology
                        .land_edges
                        .entry(region)
                        .or_default()
                        .push((direction, neighbor));
                }
            }
        }
        topology
    }

    /// A literal encoding of the user's own diagram: five landmasses —
    /// a 3-region "Founding continent" (A, B, C), a 2-region "Second
    /// island" (D, E), a single-region "remote island" (F), a 3-region
    /// island group (G, H, I), and a single final region (J) — 10
    /// regions total, each one real ESP32's eventual physical target
    /// (this spec's Origin). Land edges run only within each landmass;
    /// every inter-landmass connection is a real [`WaterRoute`], never
    /// a land edge — isolation by water is the entire point (Decision
    /// 2/3): it is what gives a population a real reason to discover
    /// swimming/sailing, rather than a scripted unlock.
    ///
    /// Region-index-to-letter mapping (arbitrary but fixed, chosen to
    /// literally spell the diagram's own A-J labelling since there are
    /// exactly 10 regions): A=0, B=1, C=2, D=3, E=4, F=5, G=6, H=7, I=8,
    /// J=9.
    ///
    /// Every water edge's `distance` below is a placeholder (see
    /// [`WaterRoute`]'s own doc comment) chosen for a real, deliberate
    /// relative ordering `simulation_core`'s cost function needs to be
    /// meaningfully testable, not a measured value:
    /// - Founding continent (C) <-> Second island (D): `5.0` — short
    ///   enough that a swimmer at any real `energy` can plausibly
    ///   afford it outright (Success Criterion 2).
    /// - Founding continent (A) <-> remote island F: `40.0` — long
    ///   enough that *no* swimmer, at any real `energy_capacity`
    ///   (which never exceeds `1.0`), can ever afford it unassisted
    ///   (Success Criterion 3) — a real mechanical consequence of
    ///   `simulation_core::WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT`'s
    ///   own chosen magnitude, not an independently-asserted "this one
    ///   is the long one" label.
    /// - F <-> G/H/I island group: `15.0`, and G/H/I <-> J: `20.0` —
    ///   both plausible mid-range placeholders with no test depending
    ///   on their exact value.
    pub fn diagram_reference() -> Self {
        let a = RegionId::new(0);
        let b = RegionId::new(1);
        let c = RegionId::new(2);
        let d = RegionId::new(3);
        let e = RegionId::new(4);
        let f = RegionId::new(5);
        let g = RegionId::new(6);
        let h = RegionId::new(7);
        let i = RegionId::new(8);
        let j = RegionId::new(9);

        let mut topology = Self::default();

        // Founding continent: A-B-C, a row of three.
        topology.add_land_edge(a, Direction::East, b);
        topology.add_land_edge(b, Direction::East, c);
        // Second island: D-E, a row of two.
        topology.add_land_edge(d, Direction::East, e);
        // G/H/I island group: a row of three.
        topology.add_land_edge(g, Direction::East, h);
        topology.add_land_edge(h, Direction::East, i);
        // F and J are each a single region: no internal land edges.

        // Maritime routes, per the diagram.
        topology.add_water_edge(c, Direction::East, d, 5.0); // founding continent <-> second island
        topology.add_water_edge(a, Direction::North, f, 40.0); // founding continent <-> F
        topology.add_water_edge(f, Direction::East, g, 15.0); // F <-> G/H/I group
        topology.add_water_edge(i, Direction::East, j, 20.0); // G/H/I <-> J

        topology
    }
}

impl LandAdjacency for WorldTopology {
    fn neighbor(&self, region: RegionId, direction: Direction) -> Option<RegionId> {
        WorldTopology::neighbor(self, region, direction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- flat_six_region_grid: Deployment Scope's equivalence
    // requirement — identical answers to every region/direction
    // `RegionGridLayout::default()`'s own test module already proves.

    #[test]
    fn flat_six_region_grid_matches_region_grid_layout_default_for_every_region_and_direction() {
        let topology = WorldTopology::flat_six_region_grid();
        let legacy = RegionGridLayout::default();
        for index in 0..legacy.total_regions {
            let region = RegionId::new(index);
            for direction in ALL_DIRECTIONS {
                assert_eq!(
                    topology.neighbor(region, direction),
                    legacy.neighbor(region, direction),
                    "region {index} direction {direction:?} must match RegionGridLayout::default() exactly"
                );
            }
        }
    }

    #[test]
    fn flat_six_region_grid_has_no_water_edges_anywhere() {
        let topology = WorldTopology::flat_six_region_grid();
        for index in 0..6 {
            let region = RegionId::new(index);
            for direction in ALL_DIRECTIONS {
                assert_eq!(topology.water_neighbor(region, direction), None);
            }
        }
    }

    // --- diagram_reference: Success Criterion 1.

    #[test]
    fn diagram_reference_founding_continent_is_a_connected_three_region_row() {
        let topology = WorldTopology::diagram_reference();
        let (a, b, c) = (RegionId::new(0), RegionId::new(1), RegionId::new(2));
        assert_eq!(topology.neighbor(a, Direction::East), Some(b));
        assert_eq!(topology.neighbor(b, Direction::West), Some(a));
        assert_eq!(topology.neighbor(b, Direction::East), Some(c));
        assert_eq!(topology.neighbor(c, Direction::West), Some(b));
        // No wraparound land edge directly from A to C.
        assert_eq!(topology.neighbor(a, Direction::West), None);
        assert_eq!(topology.neighbor(c, Direction::East), None);
    }

    #[test]
    fn diagram_reference_second_island_is_a_connected_two_region_pair() {
        let topology = WorldTopology::diagram_reference();
        let (d, e) = (RegionId::new(3), RegionId::new(4));
        assert_eq!(topology.neighbor(d, Direction::East), Some(e));
        assert_eq!(topology.neighbor(e, Direction::West), Some(d));
    }

    #[test]
    fn diagram_reference_g_h_i_group_is_a_connected_three_region_row() {
        let topology = WorldTopology::diagram_reference();
        let (g, h, i) = (RegionId::new(6), RegionId::new(7), RegionId::new(8));
        assert_eq!(topology.neighbor(g, Direction::East), Some(h));
        assert_eq!(topology.neighbor(h, Direction::West), Some(g));
        assert_eq!(topology.neighbor(h, Direction::East), Some(i));
        assert_eq!(topology.neighbor(i, Direction::West), Some(h));
    }

    #[test]
    fn diagram_reference_f_and_j_have_no_land_edges_at_all() {
        let topology = WorldTopology::diagram_reference();
        let f = RegionId::new(5);
        let j = RegionId::new(9);
        for direction in ALL_DIRECTIONS {
            assert_eq!(topology.neighbor(f, direction), None);
            assert_eq!(topology.neighbor(j, direction), None);
        }
    }

    #[test]
    fn diagram_reference_has_exactly_the_four_water_edges_the_diagram_shows() {
        let topology = WorldTopology::diagram_reference();
        let (a, c, d, f, g, i, j) = (
            RegionId::new(0),
            RegionId::new(2),
            RegionId::new(3),
            RegionId::new(5),
            RegionId::new(6),
            RegionId::new(8),
            RegionId::new(9),
        );
        assert_eq!(
            topology.water_neighbor(c, Direction::East).map(|(r, _)| r),
            Some(d),
            "founding continent <-> second island"
        );
        assert_eq!(
            topology.water_neighbor(d, Direction::West).map(|(r, _)| r),
            Some(c),
            "the same route must be real from the other shore too"
        );
        assert_eq!(
            topology.water_neighbor(a, Direction::North).map(|(r, _)| r),
            Some(f),
            "founding continent <-> remote island F"
        );
        assert_eq!(
            topology.water_neighbor(f, Direction::East).map(|(r, _)| r),
            Some(g),
            "F <-> G/H/I island group"
        );
        assert_eq!(
            topology.water_neighbor(i, Direction::East).map(|(r, _)| r),
            Some(j),
            "G/H/I <-> J"
        );
        // No land edge exists in parallel with any of these water
        // edges -- water replaces land here, it doesn't supplement it.
        assert_eq!(topology.neighbor(c, Direction::East), None);
        assert_eq!(topology.neighbor(a, Direction::North), None);
    }

    #[test]
    fn diagram_reference_long_crossing_is_longer_than_the_short_one() {
        let topology = WorldTopology::diagram_reference();
        let short = topology
            .water_neighbor(RegionId::new(2), Direction::East)
            .expect("continent <-> second island route must exist")
            .1
            .distance;
        let long = topology
            .water_neighbor(RegionId::new(0), Direction::North)
            .expect("continent <-> F route must exist")
            .1
            .distance;
        assert!(long > short);
    }
}
