//! Real predator entities — SPEC-nature-predators-and-nightfall.md Task
//! N1.2. Sibling to [`crate::FireGrid`]'s shape: runtime-created, never
//! world-gen-placed; a `PredatorGrid` starts with **zero** entries, the
//! same "nothing exists until play creates it" lifecycle `fire.rs`'s own
//! module doc explains for `Fire` — a predator is not a terrain-
//! intrinsic fact either, it is a real consequence of nightfall.
//!
//! Predators are plain position-and-state world data, never routed
//! through the `Brain`/`ActionKind` machinery that governs the studied
//! population (see the spec's Code Style section) — there is
//! deliberately no `Brain` field, no `ActionKind`, no learned policy
//! here. Movement and spawn logic are simple and deterministic given a
//! seed, same discipline `raw_materials.rs`'s hand-rolled splitmix64
//! PRNG already uses for this project's "small helpers are duplicated
//! per crate, no new `rand` dependency" convention.
//!
//! This task (N1.2) only builds the entity and its physical facts
//! (position, spawn/move/despawn mechanics) against a plain `bool`
//! `is_night` parameter supplied by the caller — Task N1.1's real
//! `is_night(tick)` function lives in `simulation-core` and is not yet
//! committed, so this module deliberately does not depend on it; a
//! later wiring task (N2.1) supplies the real value.

use motor::{Direction, LocalPosition};

/// A single predator at specific tile coordinates. Holds the physical
/// fact of its position only — never a semantic "this is hunting
/// individual #3" flag or anything `Brain`/`ActionKind`-shaped, per the
/// spec's explicit Boundary that predators stay outside that machinery
/// entirely.
struct Predator {
    position: LocalPosition,
}

/// Tunable parameters for predator spawn/sensing. Calibration
/// placeholders, not guessed-and-locked — same "Plan-phase calibration"
/// status `FireConfig`'s own doc comment describes for its uncalibrated
/// defaults; the real spawn density/sensing-range values are later
/// wiring-task (N2+) calibration work against a real population, not
/// fixed here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PredatorConfig {
    /// Probability, each night tick [`PredatorGrid::advance_all`] is
    /// called, that exactly one new predator spawns (subject to
    /// [`max_predators`](Self::max_predators) and at least one living
    /// individual existing to spawn near). At most one spawn attempt
    /// per tick — same "start simple" discipline the spec's Open
    /// Questions section applies to "multiple predators per
    /// individual."
    pub spawn_probability_per_night_tick: f32,
    /// How far (Manhattan distance, in tiles) a predator can sense a
    /// living individual. A predator with no living individual within
    /// this range of its current position does not move this tick —
    /// Manhattan distance is used (rather than `FireGrid`'s Euclidean
    /// `heat_radius`) because predator movement itself is a cardinal,
    /// one-tile-per-axis step (see [`step_toward`]); Manhattan distance
    /// is the real number of such steps away a target is, which is the
    /// physically honest quantity to gate "can it even get there" on.
    pub sensing_range: u32,
    /// Hard cap on simultaneously-live predators. Without one, a
    /// sustained run of night ticks with a nonzero spawn probability
    /// and a nonempty population would let the predator count grow
    /// without bound — a real resource leak. This is the bounded-
    /// growth mechanism the spec's acceptance criteria require;
    /// unlike `FireGrid` (bounded naturally by fuel exhaustion),
    /// predators have no per-entity exhaustion, so the grid itself
    /// enforces the bound directly.
    pub max_predators: usize,
}

impl Default for PredatorConfig {
    /// **Re-measured down from an initial guess** (`spawn_probability_
    /// per_night_tick: 0.05`, `max_predators: 8`) during Task N2.1's
    /// real wiring (`simulation_core::apply_tick_predators`, dispatched
    /// from `applications/region-node`'s live tick loop) — the same
    /// "sweep until the real survival test still passes with margin,
    /// don't guess-and-ship" discipline `simulation_core::
    /// BASE_STRIKE_INJURY_AMOUNT`'s own doc comment already used.
    /// `region-node`'s own
    /// `a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all`
    /// (a real 5-seed, 2,500-tick sweep) regressed to `2/5` seeds
    /// surviving at the initial guess (down from `5/5` with no
    /// predators at all); `0.01`/`2` recovered it to `4/5`, with
    /// comfortable margin on 4 of those 5 seeds (13, 20, 12, and 24 of
    /// 20 founders living, against a `10`-founder bare-minimum
    /// threshold) — only the one seed that was already closest to that
    /// threshold before predators existed (`~10`/20 — now recorded
    /// directly in that test's own doc comment, per an independent
    /// review's correction; it previously had no per-seed breakdown to
    /// cite) dipped slightly under (`9`/20). Still a
    /// **placeholder, not fully calibrated** — same documented status
    /// every other uncalibrated constant in this project carries.
    fn default() -> Self {
        Self {
            spawn_probability_per_night_tick: 0.01,
            sensing_range: 6,
            max_predators: 2,
        }
    }
}

/// A region's real, dynamically-created predators. Unlike
/// [`crate::ForagingGrid`]/[`crate::RawMaterialGrid`], there is no
/// `generate(region, config, seed)` — this grid starts empty, exactly
/// like [`crate::FireGrid`], and is populated only by
/// [`advance_all`](Self::advance_all) spawning predators during real
/// night ticks.
pub struct PredatorGrid {
    predators: Vec<Predator>,
    config: PredatorConfig,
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

fn manhattan_distance(a: LocalPosition, b: LocalPosition) -> u32 {
    let dx = (a.x as i64 - b.x as i64).unsigned_abs() as u32;
    let dy = (a.y as i64 - b.y as i64).unsigned_abs() as u32;
    dx + dy
}

/// The nearest of `candidates` to `from` that is within `sensing_range`
/// (Manhattan distance), if any — ties broken by iteration/insertion
/// order (deterministic), same tie-break discipline
/// `FireGrid::nearby_fire_remaining_fuel` already uses for its own
/// "nearest of several in range" query.
fn nearest_within_range(
    from: LocalPosition,
    candidates: &[LocalPosition],
    sensing_range: u32,
) -> Option<LocalPosition> {
    candidates
        .iter()
        .map(|&position| (manhattan_distance(from, position), position))
        .filter(|(distance, _)| *distance <= sensing_range)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, position)| position)
}

/// A single cardinal step from `from` toward `to` — simple Manhattan
/// movement, no pathfinding/diagonals, reusing `motor::Direction::delta`
/// (the project's existing adjacent-tile math) rather than inventing new
/// vector arithmetic. Moves along whichever axis currently has the
/// larger absolute remaining distance (ties broken toward the x-axis);
/// this never overshoots `to` since each step only ever closes distance
/// on an axis where real distance remains, so a predator that starts at
/// or beyond a valid `to` can never be pushed negative or past it.
fn step_toward(from: LocalPosition, to: LocalPosition) -> LocalPosition {
    let dx = to.x as i64 - from.x as i64;
    let dy = to.y as i64 - from.y as i64;
    if dx == 0 && dy == 0 {
        return from;
    }
    let direction = if dx.abs() >= dy.abs() {
        if dx > 0 {
            Direction::East
        } else {
            Direction::West
        }
    } else if dy > 0 {
        Direction::South
    } else {
        Direction::North
    };
    let (ddx, ddy) = direction.delta();
    LocalPosition {
        x: (from.x as i64 + ddx).max(0) as u32,
        y: (from.y as i64 + ddy).max(0) as u32,
    }
}

impl PredatorGrid {
    /// A new, empty `PredatorGrid` — no predators exist at construction,
    /// per this module's doc comment.
    pub fn new(config: PredatorConfig) -> Self {
        Self {
            predators: Vec::new(),
            config,
        }
    }

    pub fn predator_count(&self) -> usize {
        self.predators.len()
    }

    /// Every currently-live predator's position. Test/introspection hook
    /// plus whatever Task N2 (real attack wiring) needs to enumerate
    /// predators against a population.
    pub fn positions(&self) -> impl Iterator<Item = LocalPosition> + '_ {
        self.predators.iter().map(|p| p.position)
    }

    /// Whether a predator currently occupies exactly `(x, y)` — the
    /// minimal "is a predator at this exact tile" query Task N2's
    /// adjacency-checking plausibly needs, same minimal-shape discipline
    /// `FireGrid::remaining_fuel_at` uses for exact-tile lookups.
    pub fn predator_at(&self, x: u32, y: u32) -> bool {
        self.predators
            .iter()
            .any(|p| p.position.x == x && p.position.y == y)
    }

    /// Advances the grid by one tick.
    ///
    /// If `!is_night`, every predator is **despawned** (removed
    /// outright) and this returns early — the spec's Open Question
    /// ("despawn or go dormant?") is resolved here in favor of despawn:
    /// a dormant predator would need an alive/dormant flag threaded
    /// through every query in this module (`positions`, `predator_at`,
    /// future N2 adjacency checks would all need to filter it out), for
    /// no concrete beneficiary yet — no consumer in this spec needs a
    /// predator's identity or state to persist across a day/night
    /// boundary (a freshly-spawned predator the following night is
    /// behaviorally indistinguishable from a "reawakened" dormant one,
    /// since predators carry no memory/target history). Despawn is the
    /// cheaper-to-implement-correctly option the spec's Open Question
    /// explicitly says to prefer absent a concrete reason otherwise, and
    /// it reuses the exact same "clear what shouldn't exist anymore"
    /// shape `FireGrid::advance_all`'s fuel-exhaustion `retain` already
    /// models.
    ///
    /// If `is_night`, in order:
    /// 1. Every existing predator takes one [`step_toward`] its nearest
    ///    living individual within `sensing_range` (via
    ///    [`nearest_within_range`]), or does not move if none is in
    ///    range. This happens *before* this tick's spawn (below) so a
    ///    freshly-spawned predator is never also moved away the same
    ///    tick it appears.
    /// 2. At most one new predator may spawn, gated on all of: the
    ///    `max_predators` cap not yet reached, at least one living
    ///    individual existing to spawn near, and a
    ///    `spawn_probability_per_night_tick` roll succeeding. A spawning
    ///    predator appears at the exact position of a (deterministically
    ///    RNG-chosen) living individual — the real, simple "near the
    ///    population" placement rule; a radius-based near-but-not-on
    ///    placement was considered and rejected as unnecessary
    ///    complexity with no behavioral requirement driving it at this
    ///    task's scope.
    ///
    /// `rng_seed_component` seeds this call's spawn roll independently
    /// of every other hand-rolled PRNG stream in this crate (own salt
    /// constant, same "never silently correlate" discipline
    /// `raw_materials.rs`'s module doc describes) — the same
    /// `rng_seed_component` sequence (e.g. the real tick number) always
    /// produces the same spawn decisions, which is what "deterministic
    /// given a seed" means here: determinism is the caller's
    /// responsibility to supply a real, varying `rng_seed_component`
    /// (e.g. the tick number) across ticks, not this function's to
    /// invent one internally.
    pub fn advance_all(
        &mut self,
        is_night: bool,
        living_individual_positions: &[LocalPosition],
        rng_seed_component: u64,
    ) {
        if !is_night {
            self.predators.clear();
            return;
        }

        for predator in &mut self.predators {
            if let Some(target) = nearest_within_range(
                predator.position,
                living_individual_positions,
                self.config.sensing_range,
            ) {
                predator.position = step_toward(predator.position, target);
            }
        }

        if self.predators.len() < self.config.max_predators
            && !living_individual_positions.is_empty()
        {
            let mut state = rng_seed_component ^ 0xD1E6_D1E6_D1E6_D1E6;
            if unit_float(&mut state) < self.config.spawn_probability_per_night_tick {
                let index = (splitmix64(&mut state) as usize) % living_individual_positions.len();
                self.predators.push(Predator {
                    position: living_individual_positions[index],
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always_spawns_config() -> PredatorConfig {
        PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 6,
            max_predators: 1,
        }
    }

    #[test]
    fn a_predator_grid_starts_with_zero_predators() {
        let predators = PredatorGrid::new(PredatorConfig::default());
        assert_eq!(predators.predator_count(), 0);
    }

    #[test]
    fn a_predator_never_exists_during_the_day() {
        let mut predators = PredatorGrid::new(always_spawns_config());
        let population = [LocalPosition { x: 5, y: 5 }];

        // Daytime: no spawn should ever occur, regardless of spawn
        // probability or population.
        predators.advance_all(false, &population, 1);
        assert_eq!(predators.predator_count(), 0);

        // Night: a predator should now spawn.
        predators.advance_all(true, &population, 2);
        assert_eq!(predators.predator_count(), 1);

        // Back to day: the real predator that just existed must be gone.
        predators.advance_all(false, &population, 3);
        assert_eq!(predators.predator_count(), 0);
    }

    #[test]
    fn advance_all_despawns_every_predator_at_dawn() {
        let mut predators = PredatorGrid::new(always_spawns_config());
        let population = [LocalPosition { x: 2, y: 2 }];
        predators.advance_all(true, &population, 7);
        assert_eq!(predators.predator_count(), 1);

        predators.advance_all(false, &population, 8);
        assert_eq!(
            predators.predator_count(),
            0,
            "every predator must be despawned once it is no longer night"
        );
    }

    #[test]
    fn a_freshly_spawned_predator_appears_at_a_living_individuals_position() {
        let mut predators = PredatorGrid::new(always_spawns_config());
        let population = [LocalPosition { x: 9, y: 3 }];
        predators.advance_all(true, &population, 42);
        assert_eq!(predators.predator_count(), 1);
        assert!(
            predators.predator_at(9, 3),
            "the spawned predator should appear near (here: exactly at) the only living individual"
        );
    }

    #[test]
    fn spawning_never_happens_with_no_living_individuals() {
        let mut predators = PredatorGrid::new(always_spawns_config());
        predators.advance_all(true, &[], 1);
        assert_eq!(
            predators.predator_count(),
            0,
            "nothing to spawn near means no spawn, even at a 100% spawn probability"
        );
    }

    #[test]
    fn movement_is_deterministic_given_the_same_rng_seed_component_sequence() {
        let population = [LocalPosition { x: 20, y: 20 }];
        let far_population = [LocalPosition { x: 0, y: 0 }];

        let mut run_a = PredatorGrid::new(always_spawns_config());
        run_a.advance_all(true, &population, 100);
        run_a.advance_all(true, &far_population, 101);
        run_a.advance_all(true, &far_population, 102);

        let mut run_b = PredatorGrid::new(always_spawns_config());
        run_b.advance_all(true, &population, 100);
        run_b.advance_all(true, &far_population, 101);
        run_b.advance_all(true, &far_population, 102);

        let positions_a: Vec<LocalPosition> = run_a.positions().collect();
        let positions_b: Vec<LocalPosition> = run_b.positions().collect();
        assert_eq!(
            positions_a, positions_b,
            "identical rng_seed_component sequences must produce identical positions"
        );
    }

    #[test]
    fn a_predator_moves_one_step_toward_the_nearest_living_individual_in_range() {
        let mut predators = PredatorGrid::new(always_spawns_config());
        let spawn_population = [LocalPosition { x: 10, y: 10 }];
        predators.advance_all(true, &spawn_population, 1);
        assert!(predators.predator_at(10, 10));

        // A living individual 3 tiles east, well within the default
        // sensing_range of 6.
        let target_population = [LocalPosition { x: 13, y: 10 }];
        predators.advance_all(true, &target_population, 2);

        assert!(
            predators.predator_at(11, 10),
            "predator should have stepped exactly one tile east toward (13, 10)"
        );
    }

    #[test]
    fn a_predator_does_not_move_with_no_living_individual_within_sensing_range() {
        let mut predators = PredatorGrid::new(PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 2,
            max_predators: 1,
        });
        let spawn_population = [LocalPosition { x: 10, y: 10 }];
        predators.advance_all(true, &spawn_population, 1);
        assert!(predators.predator_at(10, 10));

        // Far outside sensing_range of 2.
        let far_population = [LocalPosition { x: 50, y: 50 }];
        predators.advance_all(true, &far_population, 2);

        assert!(
            predators.predator_at(10, 10),
            "predator must not move when nothing is within sensing_range"
        );
    }

    #[test]
    fn predator_count_never_exceeds_the_configured_cap_under_sustained_night_ticks() {
        let config = PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 100,
            max_predators: 3,
        };
        let mut predators = PredatorGrid::new(config);
        let population = [
            LocalPosition { x: 0, y: 0 },
            LocalPosition { x: 1, y: 1 },
            LocalPosition { x: 2, y: 2 },
        ];
        for tick in 0..500u64 {
            predators.advance_all(true, &population, tick);
            assert!(
                predators.predator_count() <= 3,
                "predator_count ({}) must never exceed the configured cap",
                predators.predator_count()
            );
        }
        assert_eq!(
            predators.predator_count(),
            3,
            "with a 100% spawn probability and a nonempty population, the cap should be reached"
        );
    }

    #[test]
    fn positions_reports_every_live_predator() {
        let config = PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 100,
            max_predators: 2,
        };
        let mut predators = PredatorGrid::new(config);
        let population = [LocalPosition { x: 4, y: 4 }, LocalPosition { x: 8, y: 8 }];
        predators.advance_all(true, &population, 1);
        predators.advance_all(true, &population, 2);
        let positions: Vec<LocalPosition> = predators.positions().collect();
        assert_eq!(positions.len(), predators.predator_count());
    }

    #[test]
    fn predator_at_is_false_where_no_predator_stands() {
        let predators = PredatorGrid::new(PredatorConfig::default());
        assert!(!predators.predator_at(0, 0));
    }
}
