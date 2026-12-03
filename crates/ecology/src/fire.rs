//! Discrete, bounded-duration lit-fire entities — SPEC-thermal-and-
//! shelter.md Task T2.2. Sibling to [`crate::RawMaterialGrid`], but with
//! an opposite lifecycle: `RawMaterialGrid`/`ForagingGrid` both place
//! their contents at world-gen (`generate(region, config, seed)`);
//! `FireGrid` starts with **zero** fires — nothing is placed up front —
//! because a fire is not a terrain-intrinsic fact, it is a real
//! consequence of play: an individual holding gathered `Wood` igniting
//! it via `Manipulate` (T2.3, not built here). This module only
//! provides the entity and its physical facts (position, remaining
//! fuel, heat radius); it does not decide *when* ignition is legal —
//! that is `Manipulate`'s real consequence, wired in `simulation_core`
//! by a later task, exactly like `raw_materials.rs`'s own doc comment
//! describes for `take_at`/`place_at`.

/// A single lit fire at specific tile coordinates. Holds physical facts
/// only (position, remaining fuel) — never a semantic "this individual
/// discovered fire" flag, per the spec's Code Style section.
struct Fire {
    x: u32,
    y: u32,
    remaining_fuel: f32,
}

/// Tunable parameters for how a fire behaves once lit. Calibration
/// placeholder, not guessed-and-locked — same "Plan-phase calibration"
/// status `ForagingConfig::placement_probability`'s original value and
/// `RawMaterialConfig::placement_probability` both carried before any
/// real measurement existed; the real tick-count-to-extinguish and
/// heat-radius/boost values are wiring-task (T2.3+) calibration work,
/// not fixed here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FireConfig {
    /// Fuel consumed per [`FireGrid::advance_all`] call. A fire ignited
    /// with `fuel_amount` extinguishes after roughly
    /// `fuel_amount / fuel_consumption_per_tick` ticks.
    pub fuel_consumption_per_tick: f32,
    /// Tiles within this Euclidean distance of a lit fire (inclusive)
    /// feel its heat — the real "heat radius" the spec's acceptance
    /// criterion names.
    pub heat_radius: f32,
    /// How much a fire raises the *effective* ambient temperature for
    /// anyone within `heat_radius`, added to the real per-tile ambient
    /// and clamped to the project's standard `0.0..=1.0` bounded-vital
    /// range (same range `BiologicalState.temperature`/
    /// `geography::Tile.temperature` already use) — see
    /// [`FireGrid::effective_ambient_near`].
    pub ambient_boost: f32,
}

impl Default for FireConfig {
    fn default() -> Self {
        Self {
            fuel_consumption_per_tick: 0.01,
            heat_radius: 2.0,
            ambient_boost: 0.3,
        }
    }
}

/// A region's real, dynamically-created lit fires. Unlike
/// [`crate::ForagingGrid`]/[`crate::RawMaterialGrid`], there is no
/// `generate(region, config, seed)` — this grid starts empty and is
/// populated only by [`ignite_at`](Self::ignite_at) during play.
pub struct FireGrid {
    fires: Vec<Fire>,
    config: FireConfig,
}

impl FireGrid {
    /// A new, empty `FireGrid` — no fires placed at world-gen, per this
    /// module's doc comment.
    pub fn new(config: FireConfig) -> Self {
        Self {
            fires: Vec::new(),
            config,
        }
    }

    pub fn fire_count(&self) -> usize {
        self.fires.len()
    }

    /// Lights a new fire at `(x, y)` with `fuel_amount` fuel. Returns
    /// `false` (and changes nothing) if `fuel_amount` is non-positive, or
    /// if a fire is already lit at exactly `(x, y)` — a tile can only
    /// have one lit fire at a time, so re-igniting an already-lit tile
    /// is a no-op rather than stacking fuel; a caller wanting to add
    /// fuel to an existing fire needs a separate, explicit API (not
    /// built here — T2.3's concern if it turns out to be needed).
    /// This is the real API surface a future `Manipulate`-driven
    /// ignition consequence (T2.3) calls into.
    pub fn ignite_at(&mut self, x: u32, y: u32, fuel_amount: f32) -> bool {
        if fuel_amount <= 0.0 {
            return false;
        }
        if self.fires.iter().any(|f| f.x == x && f.y == y) {
            return false;
        }
        self.fires.push(Fire {
            x,
            y,
            remaining_fuel: fuel_amount,
        });
        true
    }

    /// Advances every lit fire by one tick of fuel consumption,
    /// extinguishing (removing) any fire whose fuel has run out — same
    /// per-tick-driver shape as [`crate::ForagingGrid::regenerate_all`].
    pub fn advance_all(&mut self) {
        for fire in &mut self.fires {
            fire.remaining_fuel -= self.config.fuel_consumption_per_tick;
        }
        self.fires.retain(|f| f.remaining_fuel > 0.0);
    }

    /// The remaining fuel of the fire at exactly `(x, y)`, if one is
    /// lit there — `None` if nothing is burning at that tile. Mostly a
    /// test/introspection hook; the real consumer-facing query is
    /// [`effective_ambient_near`](Self::effective_ambient_near).
    pub fn remaining_fuel_at(&self, x: u32, y: u32) -> Option<f32> {
        self.fires
            .iter()
            .find(|f| f.x == x && f.y == y)
            .map(|f| f.remaining_fuel)
    }

    /// The remaining fuel of the nearest lit fire within `heat_radius`
    /// of `(x, y)`, if any — `None` if no fire is close enough to be
    /// felt here. This is the real "is there a lit fire near this
    /// position, and how intense/long-burning is it" query
    /// `SPEC-thermal-and-shelter.md` Task T3.2's cooking mechanism
    /// needs. Unlike [`remaining_fuel_at`](Self::remaining_fuel_at)
    /// (exact-tile only), this reuses the exact same within-
    /// `heat_radius` reachability [`effective_ambient_near`]
    /// (Self::effective_ambient_near) already checks, so "near enough
    /// to warm you" and "near enough to cook/burn your food" are the
    /// same real distance rule, not two different ones invented for
    /// the same physical fire.
    ///
    /// `remaining_fuel` (not some derived "how long it's been burning"
    /// value) is deliberately what's returned: `Fire` only ever tracks
    /// position and remaining fuel (see this module's struct
    /// definition) — there is no independent ignition-time/age field to
    /// honestly derive a duration from. Remaining fuel is the real,
    /// already-queryable physical fact that stands in for "how far
    /// along this fire is": high remaining fuel is a fresh, well-fed
    /// fire; low remaining fuel is one running out, guttering and
    /// flaring unevenly as it approaches extinguishing — the real
    /// signal the cooking mechanism's burn risk ties to.
    ///
    /// When multiple fires are within range (rare — fires are sparse,
    /// player-ignited entities created one at a time via `ignite_at`,
    /// never placed in bulk at world-gen), the nearest by Euclidean
    /// distance wins (ties broken by iteration/insertion order, itself
    /// deterministic): the fire doing the most direct cooking is the
    /// one actually closest, not an arbitrary one.
    pub fn nearby_fire_remaining_fuel(&self, x: u32, y: u32) -> Option<f32> {
        self.fires
            .iter()
            .filter_map(|f| {
                let dx = f.x as i64 - x as i64;
                let dy = f.y as i64 - y as i64;
                let distance = ((dx * dx + dy * dy) as f32).sqrt();
                (distance <= self.config.heat_radius).then_some((distance, f.remaining_fuel))
            })
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
            .map(|(_, fuel)| fuel)
    }

    /// The effective ambient temperature at `(x, y)`: `base_ambient`
    /// boosted by `ambient_boost` (clamped to `0.0..=1.0`) if any lit
    /// fire is within `heat_radius` tiles, else `base_ambient`
    /// unchanged. This is the real API surface T2.3/the thermal-wiring
    /// work calls into — it never mutates anything and never knows
    /// about `BiologicalState`, matching `motor::evaluate_action_with`'s
    /// "the world decides... never the brain" rule by staying a pure
    /// environmental fact, not a side effect.
    pub fn effective_ambient_near(&self, x: u32, y: u32, base_ambient: f32) -> f32 {
        let near_a_fire = self.fires.iter().any(|f| {
            let dx = f.x as i64 - x as i64;
            let dy = f.y as i64 - y as i64;
            ((dx * dx + dy * dy) as f32).sqrt() <= self.config.heat_radius
        });
        if near_a_fire {
            (base_ambient + self.config.ambient_boost).clamp(0.0, 1.0)
        } else {
            base_ambient
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignite_at_creates_a_real_fire_with_the_given_fuel() {
        let mut fires = FireGrid::new(FireConfig::default());
        assert_eq!(fires.fire_count(), 0);
        let ignited = fires.ignite_at(5, 5, 1.0);
        assert!(ignited, "ignition with positive fuel should succeed");
        assert_eq!(fires.fire_count(), 1);
        assert_eq!(fires.remaining_fuel_at(5, 5), Some(1.0));
    }

    #[test]
    fn a_fire_grid_starts_with_zero_fires() {
        // Unlike ForagingGrid/RawMaterialGrid, nothing is placed at
        // construction — fires only exist once ignite_at is called.
        let fires = FireGrid::new(FireConfig::default());
        assert_eq!(fires.fire_count(), 0);
    }

    #[test]
    fn igniting_with_non_positive_fuel_fails_and_changes_nothing() {
        let mut fires = FireGrid::new(FireConfig::default());
        assert!(!fires.ignite_at(1, 1, 0.0));
        assert!(!fires.ignite_at(1, 1, -5.0));
        assert_eq!(fires.fire_count(), 0);
    }

    #[test]
    fn igniting_an_already_lit_tile_fails_rather_than_stacking_fuel() {
        let mut fires = FireGrid::new(FireConfig::default());
        assert!(fires.ignite_at(3, 3, 1.0));
        let second = fires.ignite_at(3, 3, 1.0);
        assert!(!second, "a second ignition at an already-lit tile must fail");
        assert_eq!(fires.fire_count(), 1);
        assert_eq!(
            fires.remaining_fuel_at(3, 3),
            Some(1.0),
            "the original fire's fuel must be untouched by the failed re-ignition"
        );
    }

    #[test]
    fn advance_all_decreases_remaining_fuel_each_tick() {
        let mut fires = FireGrid::new(FireConfig {
            fuel_consumption_per_tick: 0.1,
            ..FireConfig::default()
        });
        fires.ignite_at(0, 0, 1.0);
        fires.advance_all();
        let remaining = fires
            .remaining_fuel_at(0, 0)
            .expect("fire should still be lit after one tick");
        assert!(
            (remaining - 0.9).abs() < 1e-6,
            "expected remaining fuel ~0.9, got {remaining}"
        );
    }

    #[test]
    fn a_fire_extinguishes_once_its_fuel_is_exhausted() {
        let mut fires = FireGrid::new(FireConfig {
            fuel_consumption_per_tick: 0.25,
            ..FireConfig::default()
        });
        fires.ignite_at(2, 2, 1.0);
        for _ in 0..4 {
            fires.advance_all();
        }
        assert_eq!(
            fires.fire_count(),
            0,
            "fire should be fully extinguished (removed) once fuel reaches zero"
        );
        assert_eq!(fires.remaining_fuel_at(2, 2), None);
    }

    #[test]
    fn an_extinguished_fire_stays_gone_under_further_ticks() {
        let mut fires = FireGrid::new(FireConfig {
            fuel_consumption_per_tick: 1.0,
            ..FireConfig::default()
        });
        fires.ignite_at(4, 4, 0.5);
        for _ in 0..50 {
            fires.advance_all();
        }
        assert_eq!(fires.fire_count(), 0);
    }

    #[test]
    fn effective_ambient_near_is_unchanged_with_no_fires_lit() {
        let fires = FireGrid::new(FireConfig::default());
        assert_eq!(fires.effective_ambient_near(10, 10, 0.4), 0.4);
    }

    #[test]
    fn effective_ambient_near_boosts_ambient_within_the_heat_radius() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 2.0,
            ambient_boost: 0.3,
            ..FireConfig::default()
        });
        fires.ignite_at(10, 10, 5.0);
        // (11, 11) is distance sqrt(2) ~= 1.41 from (10, 10), inside a
        // heat_radius of 2.0.
        let boosted = fires.effective_ambient_near(11, 11, 0.4);
        assert!(
            (boosted - 0.7).abs() < 1e-6,
            "expected ambient boosted to ~0.7, got {boosted}"
        );
    }

    #[test]
    fn effective_ambient_near_is_unchanged_outside_the_heat_radius() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 1.0,
            ambient_boost: 0.3,
            ..FireConfig::default()
        });
        fires.ignite_at(0, 0, 5.0);
        // Distance 10 from (0, 0), far outside a heat_radius of 1.0.
        let unaffected = fires.effective_ambient_near(10, 0, 0.4);
        assert_eq!(unaffected, 0.4, "a fire far away must not change ambient");
    }

    #[test]
    fn effective_ambient_near_never_exceeds_the_bounded_vital_ceiling() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 5.0,
            ambient_boost: 0.9,
            ..FireConfig::default()
        });
        fires.ignite_at(0, 0, 5.0);
        let boosted = fires.effective_ambient_near(0, 0, 0.9);
        assert!(
            boosted <= 1.0,
            "effective ambient must stay within the project's 0.0..=1.0 bounded-vital range, got {boosted}"
        );
    }

    #[test]
    fn remaining_fuel_at_an_unlit_tile_is_none() {
        let fires = FireGrid::new(FireConfig::default());
        assert_eq!(fires.remaining_fuel_at(7, 7), None);
    }

    #[test]
    fn nearby_fire_remaining_fuel_is_none_with_no_fires_lit() {
        let fires = FireGrid::new(FireConfig::default());
        assert_eq!(fires.nearby_fire_remaining_fuel(5, 5), None);
    }

    #[test]
    fn nearby_fire_remaining_fuel_returns_the_fuel_of_a_fire_within_heat_radius() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 2.0,
            ..FireConfig::default()
        });
        fires.ignite_at(10, 10, 0.75);
        // (11, 11) is distance sqrt(2) ~= 1.41 from (10, 10), inside a
        // heat_radius of 2.0 — same reachable tile
        // `effective_ambient_near_boosts_ambient_within_the_heat_radius`
        // already proves is "near" for the thermal query.
        assert_eq!(fires.nearby_fire_remaining_fuel(11, 11), Some(0.75));
    }

    #[test]
    fn nearby_fire_remaining_fuel_is_none_outside_the_heat_radius() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 1.0,
            ..FireConfig::default()
        });
        fires.ignite_at(0, 0, 0.75);
        assert_eq!(fires.nearby_fire_remaining_fuel(10, 0), None);
    }

    #[test]
    fn nearby_fire_remaining_fuel_picks_the_nearest_of_multiple_fires_in_range() {
        let mut fires = FireGrid::new(FireConfig {
            heat_radius: 10.0,
            ..FireConfig::default()
        });
        // Two real fires in range of (0, 0): a distant, nearly-spent one
        // and a close, fresh one. The nearest (the fresh one) must win.
        fires.ignite_at(8, 0, 0.05);
        fires.ignite_at(1, 0, 0.9);
        assert_eq!(fires.nearby_fire_remaining_fuel(0, 0), Some(0.9));
    }
}
