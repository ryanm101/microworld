//! Shared test-only helpers used by more than one of this crate's
//! integration tests. Not a `tests/<name>.rs` file itself (Cargo would
//! otherwise compile it as its own, pointless test binary) — a
//! subdirectory with `mod.rs`, included via `mod common;`, is the
//! standard way to share code between integration test binaries.

use geography::{RegionMap, REGION_SIZE};
use motor::LocalPosition;

/// The first tile (scanning row-major from the origin) whose terrain is
/// passable. Every integration test here needs a known-good starting
/// position for a founder/individual, and a freshly generated region is
/// not guaranteed to have passable terrain at `(0, 0)`.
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
