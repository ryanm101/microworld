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
    apply_metabolic_consequences, apply_thermal_consequences, apply_thirst_consequences,
    calculate_reward, BiologicalDelta, BiologicalState, MetabolicConfig, RewardWeights,
    ThermalConfig, ThirstConfig,
};
use brain_api::{Brain, Experience};
use evolution::lifetime_conversion::convert_brain;
use ecology::{
    FireConfig, FireGrid, ForageSignal, ForagingConfig, ForagingGrid, PredatorConfig,
    PredatorGrid, RawMaterialConfig, RawMaterialGrid, ResourceKind,
};
use geography::{generate_region, generate_region_at, RegionMap, TerrainType, REGION_SIZE};
use identifiers::{IndividualId, RegionId};
use migration::{attempt_boundary_crossing, BoundaryConfig, WaterRoute, WorldTopology};
use motor::{
    evaluate_action, evaluate_action_with, ActionError, ActionIntent, ActionKind, Direction,
    LocalPosition, MotorConfig,
};
use senses::Observation;
use social::{
    imitate, InteractionHistory, InteractionHistoryConfig, InteractionKind,
    LEADER_IMITATION_BONUS,
};
use std::collections::HashMap;

/// Task N1.1 (`SPEC-nature-predators-and-nightfall.md`): the length of
/// one day/night cycle, in ticks — a local copy of
/// `chronicle::digest::DAILY_TICKS` (144, at this project's existing
/// 1-tick≈10-minute convention: `144 * 10 minutes = 24 hours`), not a
/// new production dependency on `chronicle`. `simulation-core`
/// otherwise has no reason to depend on `chronicle` (an
/// observability-only, read-only layer over simulation state — see
/// that crate's "Architectural invariant" doc comment — that should
/// never gain a reverse dependency pulling its concerns back into the
/// simulation layer), so reaching one `u64` constant is not a good
/// enough reason to create one; this duplicates the value instead, per
/// this project's existing "small constants/helpers are duplicated
/// per-crate, not shared via a new dependency" convention (e.g.
/// `cooking_splitmix64`/`cooking_unit_float` above duplicate
/// `ecology::foraging`'s private `splitmix64`/`unit_float` rather than
/// requiring those to become `pub`). `chronicle` is pulled in as a
/// `[dev-dependencies]`-only crate (see `Cargo.toml`) purely so
/// `day_length_ticks_matches_chronicles_daily_ticks` (below, in `mod
/// tests`) can assert this value never silently drifts out of sync
/// with the newspaper's own day-length convention — that cross-check
/// is test-only and does not appear in this crate's production
/// dependency graph.
pub const DAY_LENGTH_TICKS: u64 = 144;

/// Task N1.1's chosen night fraction: night is the first third of each
/// [`DAY_LENGTH_TICKS`]-tick cycle (`48` ticks at `144`), day is the
/// remaining two-thirds (`96` ticks). Anchored loosely to roughly 8
/// hours of a 24-hour day spent as night — shorter than a true ~12/12
/// solar split, but a defensible real-world reference point for "time
/// spent vulnerable/resting in darkness" rather than an arbitrary
/// fraction — and, independently, `144 / 3 = 48` divides evenly with no
/// rounding/truncation ambiguity at the cycle boundary. An
/// uncalibrated placeholder, same documented status as every other
/// constant in this file (`WOOD_FUEL_PER_IGNITION`,
/// `COOKING_LOW_FUEL_THRESHOLD`, etc.) — not a claim about a realistic
/// day/night split for this world's (unspecified) latitude/season.
pub const NIGHT_LENGTH_TICKS: u64 = DAY_LENGTH_TICKS / 3;

/// Whether `tick` falls in the night portion of its day/night cycle —
/// Task N1.1's pure day/night query (`SPEC-nature-predators-and-
/// nightfall.md`), which `N2`'s predator-spawn/despawn and night-rest-
/// energy wiring will branch on. Pure and deterministic: the same
/// `tick` always returns the same answer, computed fresh from `tick`
/// alone every call, no hidden or persisted state (per the spec's "no
/// new persisted state" requirement). Night is defined as the first
/// [`NIGHT_LENGTH_TICKS`] ticks of each [`DAY_LENGTH_TICKS`]-tick cycle
/// — see [`NIGHT_LENGTH_TICKS`]'s doc comment for why that specific
/// split.
pub fn is_night(tick: u64) -> bool {
    tick % DAY_LENGTH_TICKS < NIGHT_LENGTH_TICKS
}

/// A smoother `0.0..1.0` signal than [`is_night`]'s boolean: this
/// cycle's elapsed fraction (`0.0` at the instant night begins,
/// approaching but never reaching `1.0` just before the next night
/// begins). Not consumed by anything in this crate yet — added
/// alongside [`is_night`] (the signature Task N1.1 names as the more
/// directly useful one, and the one actually wired into N2's
/// predator/shelter logic) only because a continuous value is the
/// genuinely useful shape for a future gradual dusk/dawn transition,
/// rather than [`is_night`]'s hard edge — a real, concrete anticipated
/// use (not speculative over-building) named directly in this spec's
/// own `PredatorGrid` design notes. Equally pure and deterministic.
pub fn time_of_day_fraction(tick: u64) -> f32 {
    (tick % DAY_LENGTH_TICKS) as f32 / DAY_LENGTH_TICKS as f32
}

/// Passive per-tick biological drift, applied regardless of action.
pub const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
pub const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;
/// Passive per-tick thirst rise — the same flat-constant shape as
/// [`METABOLIC_HUNGER_PER_TICK`], but deliberately set well below it.
/// Unlike food (`ForagingGrid` places patches densely across a region —
/// see `ForagingConfig::default`'s own calibration history), drinkable
/// water (`ShallowWater`/`Coast` terrain) only covers a narrow band of
/// any generated region, and nothing in this project gives a brain a
/// directional sense toward it the way `ForageSignal` does for food —
/// see `sense`'s own doc comment. A hunger-rate thirst rise would make
/// dehydration a near-certain death for any individual that doesn't
/// stumble onto a coastline by chance, which would regress the
/// `region-node` survival canary (`a_majority_of_founders_survive_past_
/// the_tick_window_that_previously_killed_them_all`) hard. This value,
/// together with [`ThirstConfig::default`]'s onset/curve, is chosen so
/// sustained *maximum* thirst is still eventually fatal (proving the
/// mechanism is real, not inert) while an individual that never once
/// drinks across the canary's full 2,500-tick window still plausibly
/// survives — placeholder, uncalibrated against any real hydration
/// timeline, same documented status as every other constant here.
pub const THIRST_PER_TICK: f32 = 0.0003;
/// How much one successful drink (`Ingest` attempted on or adjacent to
/// a real water-passable tile — see [`water_passable_tile_nearby`])
/// reduces thirst by. Deliberately the same magnitude as
/// [`INGEST_ATTEMPT_AMOUNT`] (food's own per-attempt quantity) for
/// symmetry, even though drinking has no finite pool to deplete the way
/// eating does — there is no equivalent "attempt vs. actually consumed"
/// distinction for water, so this is simply applied in full every time
/// `near_drinkable_water` is true during an `Ingest`.
pub const DRINK_THIRST_REDUCTION: f32 = 0.3;

/// Passive per-tick decay applied to `pain`/`pleasure` in
/// [`apply_tick_biology`] — `biology::BiologicalState`'s own doc
/// comments on both fields are explicit that neither decays on its
/// own ("purely caller-managed"); this is the one real tick-loop caller
/// that does it, the same way this function is already the one real
/// caller of the passive hunger/energy drift above. Equal placeholder
/// rates for both: there's no basis yet to believe pain should fade
/// faster or slower than pleasure, so symmetry is the honest default
/// until measurement says otherwise.
pub const PAIN_DECAY_PER_TICK: f32 = 0.0015;
pub const PLEASURE_DECAY_PER_TICK: f32 = 0.0015;

/// Pleasure's chosen real trigger (judgment call, SPEC-survival-
/// learning.md leaves this open): a real, already-computed restoration
/// of the individual's own body, symmetric to pain's "something bad
/// happened" (a real `social::inflict_injury` call). Two concrete,
/// already-real restoration events qualify — a successful `Ingest`'s
/// `energy_capacity` gain, and a real sheltered night `Rest`'s `energy`
/// restoration (`night_rest_restoration_per_tick`) — scaled by these
/// two independent placeholder coefficients rather than one shared
/// constant, since the two restored quantities (`energy_capacity` vs.
/// `energy`) are governed by unrelated mechanisms with no reason to
/// assume they should produce equal pleasure per unit restored.
///
/// Deliberately a fraction (`0.1`), not `1.0`: `RewardWeights::default`
/// weighs `pleasure_change` equally (`1.0`) alongside `energy_change`/
/// `nutrition_change`, which *also* already move by the exact same
/// restored amount this tick — a `1.0` coefficient here would silently
/// double-count one real event into two reward terms instead of adding
/// a genuinely secondary reinforcement signal. Measured against the
/// real `region-node` `apply_tick_imitation` salience tests (below),
/// which calibrate `MINIMUM_SALIENT_IMITATION_REWARD` against night-
/// Rest's existing energy-restoration reward magnitude: `1.0` pushed an
/// ordinary night Rest's reward over that threshold and broke two
/// already-passing tests, which is exactly the kind of real regression
/// this project's "re-measure, don't just assume" discipline exists to
/// catch. `0.1` keeps pleasure's contribution a clearly secondary
/// fraction of the primary signal it rides alongside.
pub const PLEASURE_PER_CAPACITY_RESTORED: f32 = 0.1;
pub const PLEASURE_PER_ENERGY_RESTORED: f32 = 0.1;

/// SPEC-energy-and-nutrition.md Task E2.1: how much of a full night's
/// sheltered `Rest` restoration one tick of real `Rest` contributes, at
/// the most-buffered terrain (`thermal_buffer_coefficient == 0.0`).
/// Set to exactly `1.0 / NIGHT_LENGTH_TICKS` so `NIGHT_LENGTH_TICKS`
/// consecutive sheltered `Rest` ticks restore `energy` from `0.0` all
/// the way up to `energy_capacity`'s current ceiling exactly (Success
/// Criterion 3's "a real sheltered Rest over a full simulated night
/// restores energy to the individual's current energy_capacity"), with
/// the final tick's own clamp (`BiologicalState::adjust_energy`'s
/// `.clamp(0.0, energy_capacity)`) absorbing any floating-point
/// rounding. **Replaces** Task N2.2's old
/// `NIGHT_SHELTERED_REST_MIN_ENERGY_DRAIN_FRACTION`/
/// `passive_energy_drain` mechanic (a reduced *drain*) — this spec's
/// "Never" clause is explicit that `Rest` must actively restore, not
/// merely drain less, so that mechanic is retired outright, not tuned.
/// A **documented placeholder** like every other constant in this
/// file: there is no real caloric-recovery-rate reference this project
/// has calibrated against; "one full night" is picked purely as the
/// natural, round unit of measurement for full restoration. Re-measured
/// against the real `region-node` survival-margin canary
/// (`a_majority_of_founders_survive_past_the_tick_window_that_previously_
/// killed_them_all`) after this change — see that test's own call site
/// for the numbers this value was kept at.
pub const SHELTERED_REST_RESTORATION_PER_TICK: f32 = 1.0 / NIGHT_LENGTH_TICKS as f32;

/// Lower bound of the real per-tick random fraction (of
/// [`SHELTERED_REST_RESTORATION_PER_TICK`]) an **unsheltered** real
/// night `Rest` tick restores, at the least-buffered terrain
/// (`thermal_buffer_coefficient == 1.0`) — Task E2.1. The spec's own
/// suggested starting band ("half to three-quarters of a full sheltered
/// refill"), taken directly rather than invented. A **documented
/// placeholder**, same status as every other uncalibrated constant in
/// this file.
pub const UNSHELTERED_REST_RESTORATION_MIN_FRACTION: f32 = 0.5;

/// Upper bound — see [`UNSHELTERED_REST_RESTORATION_MIN_FRACTION`]'s doc
/// comment. `0.75`, the spec's own suggested band's other edge.
pub const UNSHELTERED_REST_RESTORATION_MAX_FRACTION: f32 = 0.75;

/// Independent RNG salt mixed into the same `tick`/`position`/
/// `individual_id` seed shape [`food_burns_near_fire`] uses, so an
/// unsheltered night `Rest` roll and a same-tick cooking roll for the
/// same individual never correlate — this crate's own repeated instance
/// of the "own salt constant, never silently correlate with another
/// stream" discipline (see [`PREDATOR_RNG_SALT`]'s doc comment).
const REST_RESTORATION_RNG_SALT: u64 = 0x5245_5354_4E49_4748;

/// Real per-tick `Rest` restoration toward `energy_capacity` — Task
/// E2.1. Continuously interpolates between
/// [`SHELTERED_REST_RESTORATION_PER_TICK`] (`thermal_buffer_coefficient
/// == 0.0`, fully buffered — reaches the full rate exactly, no
/// randomness) and a real per-tick splitmix64-seeded random fraction of
/// that same rate, in [`UNSHELTERED_REST_RESTORATION_MIN_FRACTION`,
/// `UNSHELTERED_REST_RESTORATION_MAX_FRACTION`) (`thermal_buffer_
/// coefficient == 1.0`, fully exposed) — the same "lower coefficient =
/// better buffered = bigger effect" direction every other thermal-
/// buffer-scaled constant in this file already uses
/// (`passive_energy_drain`'s historical shape, [`predator_attack_damage`],
/// the thermal-drift step). The randomness comes from the exact same
/// [`cooking_splitmix64`]/[`cooking_unit_float`] approach
/// [`food_burns_near_fire`] already established (see that function's
/// doc comment), seeded independently via [`REST_RESTORATION_RNG_SALT`]
/// so the two rolls never correlate. Only ever called for a real `Rest`
/// at night (`is_night(tick) && action == Rest`); see
/// [`apply_tick_biology`]'s call site.
fn night_rest_restoration_per_tick(
    thermal_buffer_coefficient: f32,
    tick: u64,
    position: LocalPosition,
    individual_id: u64,
) -> f32 {
    let coefficient = thermal_buffer_coefficient.clamp(0.0, 1.0);
    if coefficient <= 0.0 {
        return SHELTERED_REST_RESTORATION_PER_TICK;
    }
    let mut state = tick
        ^ (position.x as u64).wrapping_mul(0x1000_0001)
        ^ (position.y as u64).wrapping_mul(0x2000_0003)
        ^ individual_id.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ REST_RESTORATION_RNG_SALT;
    let random_fraction = UNSHELTERED_REST_RESTORATION_MIN_FRACTION
        + cooking_unit_float(&mut state)
            * (UNSHELTERED_REST_RESTORATION_MAX_FRACTION
                - UNSHELTERED_REST_RESTORATION_MIN_FRACTION);
    let unsheltered_rate = SHELTERED_REST_RESTORATION_PER_TICK * random_fraction;
    SHELTERED_REST_RESTORATION_PER_TICK
        + (unsheltered_rate - SHELTERED_REST_RESTORATION_PER_TICK) * coefficient
}

/// Base rate at which `BiologicalState.temperature` moves toward a tile's
/// real ambient value each tick — see
/// [`apply_tick_biology`]'s thermal-drift step (`SPEC-thermal-and-shelter.md`
/// Task T1.3). The actual per-tick step is this rate multiplied by
/// `geography::TerrainType::thermal_buffer_coefficient()` (lower
/// coefficient = more buffered = smaller step), so this constant is the
/// *maximum* possible drift rate (fully exposed terrain), not a flat
/// rate every terrain gets.
///
/// **Placeholder, uncalibrated** against any real thermoregulation
/// model — same discipline as `biology::ThermalConfig::default()`'s own
/// onset/curve constants (see that type's module doc comment) and every
/// other uncalibrated constant this project has introduced so far. Picked
/// only to make drift and its downstream `apply_thermal_consequences`
/// damage observable within a few hundred ticks in tests, not as a claim
/// about a realistic body-temperature-equilibration timescale.
pub const THERMAL_DRIFT_BASE_RATE: f32 = 0.05;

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

/// SPEC-discovery-and-chronicle.md Task D1.4's Plan-phase qualifying-
/// threshold decision (same "placeholder, not perfectly calibrated"
/// status `ecology::raw_materials::material_range_for`'s terrain ranges
/// already carry — the *shape* of the choice is what matters here, not
/// an exactly-tuned number): a held object is sharp/hard enough to hunt
/// a live `AnimalBiomass`/`Fish` with if its `sharpness` is at least
/// [`MINIMUM_HUNTING_SHARPNESS`] AND its `hardness` is at least
/// [`MINIMUM_HUNTING_HARDNESS`] — see [`qualifies_for_hunting`].
///
/// Sharpness is the real, primary gate (an edge is what actually kills
/// and butchers); the hardness floor does almost no independent
/// discriminating work by design — every raw-material terrain range in
/// `ecology::raw_materials::material_range_for` except Forest/Wetland
/// already clears it on its own, so it mostly just rules out a sharp
/// edge embedded in something too soft/mushy to hold it (wet clay,
/// reeds), not "duller rocks."
///
/// Checked directly against `material_range_for`'s current terrain
/// ranges: only Highland's raw sharpness range (`0.3..0.7`) ever
/// reaches 0.5 on its own, and only in its upper half — every other
/// terrain's raw objects (Desert, Coast, ShallowWater, Grassland, Ice,
/// Forest, Wetland all top out at or below 0.4) can **never** qualify
/// alone, by construction of their sampled ranges. This is deliberate:
/// it is what motivates `Manipulate`/`materials::interactions::combine`
/// (which takes the **max** sharpness of the held and adjacent object)
/// as the reliable way to cross the bar on most terrain — "a plain rock
/// (high hardness, low sharpness) vs. a combined/crafted tool (higher
/// sharpness) should plausibly differ in whether they qualify," per the
/// task's design note — rather than every rock already being a
/// passable weapon on its own.
pub const MINIMUM_HUNTING_SHARPNESS: f32 = 0.5;

/// See [`MINIMUM_HUNTING_SHARPNESS`]'s doc comment — this floor is the
/// secondary, mostly-non-discriminating half of
/// [`qualifies_for_hunting`]'s precondition.
pub const MINIMUM_HUNTING_HARDNESS: f32 = 0.3;

/// `materials::interactions::separate`'s fraction for `Manipulate`'s
/// split consequence (see [`SimIndividual::apply_manipulate`]'s doc
/// comment) — how much of the held object's mass/volume the
/// individual keeps in hand, versus how much is placed back into the
/// environment.
///
/// **Placeholder, uncalibrated**, same discipline as every other
/// constant introduced this session (e.g. `MINIMUM_HUNTING_SHARPNESS`,
/// `WOOD_FUEL_PER_IGNITION`): `0.5`, an even split. There is no real
/// crafting-recipe or tool-breakdown data anywhere in this codebase yet
/// to justify any asymmetric fraction (e.g. "keep the sharp two-thirds,
/// discard the dull third") — an even split is the only value that
/// doesn't silently assert an unmeasured preference for one half over
/// the other. Revisit once a real recipe/crafting system exists to
/// calibrate against.
pub const SEPARATE_FRACTION: f32 = 0.5;

/// Minimum held-object `mass` for `Manipulate`'s separate consequence
/// to trigger at all — below this, `Manipulate` with nothing adjacent
/// stays the pre-existing legal no-op rather than splitting.
///
/// **Placeholder, uncalibrated**, same discipline as
/// [`SEPARATE_FRACTION`]. Without a floor, repeatedly `Manipulate`-ing
/// a held object with nothing adjacent would let an individual split
/// it indefinitely, producing an unbounded number of ever-smaller
/// `RawMaterialGrid` entries approaching zero mass — physically
/// meaningless ("splitting" a few grams of dust) and an unbounded
/// object-count footprint for no behavioral benefit. `0.2` is anchored
/// to `ecology::raw_materials::material_range_for`'s own sampled mass
/// ranges (the lightest terrain, Wetland, samples `0.1..0.4`): at
/// `SEPARATE_FRACTION = 0.5`, this floor guarantees neither resulting
/// half drops below `0.1`, the smallest mass this world already
/// generates naturally, so a split object never becomes lighter than
/// something the world itself considers a normal, real object.
pub const MINIMUM_SEPARATION_MASS: f32 = 0.2;

/// Whether a held object's physical properties qualify it as a hunting
/// tool for `Ingest`-ing a live hunted [`ResourceKind`]
/// (`AnimalBiomass`/`Fish` — see [`ResourceKind::requires_tool_to_acquire`]).
/// See [`MINIMUM_HUNTING_SHARPNESS`]'s doc comment for the exact
/// threshold values and the reasoning behind them.
pub fn qualifies_for_hunting(props: &materials::MaterialProperties) -> bool {
    props.sharpness >= MINIMUM_HUNTING_SHARPNESS && props.hardness >= MINIMUM_HUNTING_HARDNESS
}

/// SPEC-world-topology-and-seafaring.md Decision 3's primary gate for
/// [`qualifies_for_sailing`] — mirrors [`MINIMUM_HUNTING_SHARPNESS`]'s
/// exact calibration shape, checked directly against
/// `ecology::raw_materials::material_range_for`'s real sampled
/// `buoyancy` ranges rather than assumed:
///
/// ```text
/// Highland      -0.8..-0.3   Desert   -0.3..0.0   Coast   0.0..0.3
/// ShallowWater   -0.3..0.0    Grassland -0.2..0.2   Ice     0.3..0.6
/// Forest          0.2..0.6    Wetland   0.1..0.4
/// ```
///
/// Forest has the highest ceiling of any terrain (`0.6`, tied with
/// Ice, but Forest's floor is lower, so its range is wider and lower-
/// centered — "wood floats" is the terrain this threshold is actually
/// calibrated against). `0.4` sits exactly at Forest's own range
/// midpoint, reachable only in its upper half — the identical
/// "threshold sits in the upper half of the one terrain whose range
/// ever reaches it" shape `MINIMUM_HUNTING_SHARPNESS`'s own doc
/// comment documents for Highland/sharpness. Every other terrain's
/// buoyancy range tops out below `0.4` (Wetland's `0.4` ceiling is the
/// next-highest, and only ever reaches the threshold at its absolute
/// top) and can **never** reliably clear it, by construction of its
/// sampled range.
pub const MINIMUM_SAILING_BUOYANCY: f32 = 0.4;

/// See [`MINIMUM_SAILING_BUOYANCY`]'s doc comment — this floor is the
/// secondary, mostly-non-discriminating half of
/// [`qualifies_for_sailing`]'s precondition, mirroring
/// [`MINIMUM_HUNTING_HARDNESS`]'s role exactly: Forest's own `volume`
/// range (`0.3..1.2`) always clears this floor (its minimum sits
/// exactly at the threshold), so — just as
/// `MINIMUM_HUNTING_HARDNESS` never excludes Highland, the one terrain
/// whose sharpness can ever pass the primary gate — this floor never
/// excludes Forest, the one terrain whose buoyancy can ever pass
/// [`MINIMUM_SAILING_BUOYANCY`]. It exists only to rule out something
/// too small to plausibly carry a person (a twig, not a raft), not to
/// add a second real constraint on top of buoyancy for the terrain
/// that actually matters here.
pub const MINIMUM_SAILING_VOLUME: f32 = 0.3;

/// Whether a held object's physical properties qualify it as a real
/// boat for a maritime crossing (SPEC-world-topology-and-seafaring.md
/// Decision 3) — mirrors [`qualifies_for_hunting`] exactly in shape: a
/// primary threshold ([`MINIMUM_SAILING_BUOYANCY`]) plus a secondary,
/// mostly non-discriminating floor ([`MINIMUM_SAILING_VOLUME`]). See
/// those constants' own doc comments for the exact calibration.
///
/// **One real, honest asymmetry with `qualifies_for_hunting`, worth
/// stating plainly rather than silently glossing over:**
/// `materials::interactions::combine` takes the *maximum* of its two
/// inputs' sharpness/hardness (an extensive-feeling, "better edge
/// wins" combination), which is exactly why two individually-
/// disqualifying hunting materials can combine into one that
/// qualifies. `buoyancy` is different — a real, physically-honest
/// *intensive* property (see `combine`'s own doc comment), so a
/// combined object's buoyancy is the volume-weighted **average** of
/// its inputs, never higher than the better of the two. A combined
/// boat therefore cannot rescue buoyancy the way combining rescues
/// sharpness; what combining reliably does instead is grow `volume`
/// (strictly additive — lashing a second piece of wood to the first
/// always adds real volume) while *preserving* a buoyancy that was
/// already decent in at least one of the two pieces. This is still a
/// real, mechanical reason to combine — a single piece of driftwood
/// buoyant enough to float but too small to carry a person becomes,
/// once paired with a second buoyant piece, both big enough and still
/// buoyant enough — just not an identical trick to hunting's "two
/// zeros make a one."
pub fn qualifies_for_sailing(props: &materials::MaterialProperties) -> bool {
    props.buoyancy >= MINIMUM_SAILING_BUOYANCY && props.volume >= MINIMUM_SAILING_VOLUME
}

/// SPEC-thermal-and-shelter.md Task T2.3's Plan-phase ignition-trigger
/// design decision. The spec's Open Question offered two shapes: (a)
/// grasping Wood populates a new per-individual "carried fuel"
/// quantity (requiring either a new `BiologicalState` field or
/// repurposing `carried_resources` as a generic slot it was never
/// designed to be — both real new mechanisms), or (b) a held
/// *fire-starting tool* (a real `materials::MaterialProperties` object,
/// same type `held_object` already is) plus a real, consumable `Wood`
/// patch at the individual's own tile supplies the fuel directly from
/// the environment, with no new state at all.
///
/// (b) is what's built here (see `apply_tick_discovery`'s
/// `try_ignite_fire`): it needs zero new fields on anything — the tile
/// a `ForagingGrid` already places `Wood` on *is* the real fuel source,
/// the same "the environment holds the fact, not the individual" shape
/// `RawMaterialGrid`/`held_object` already use for `Grasp`. (a) would
/// have been the honest choice only if Wood's physical role here were
/// "something carried long-distance in bulk" — but a fire is lit at
/// wherever the individual is standing (per `FireGrid`'s own doc
/// comment: ignition is a `Manipulate` consequence at the individual's
/// current position), and `Wood` is already real and placed at exactly
/// that kind of position by T2.1 — so there is no honest reason to also
/// invent a parallel "carried" copy of the exact same resource.
///
/// The tool precondition reuses [`qualifies_for_hunting`]'s identical
/// sharp+hard thresholds rather than a separately-calibrated pair: a
/// held object sharp and hard enough to butcher live prey with (e.g. a
/// Highland flint-like edge — see `ecology::raw_materials`'s own
/// calibration note) is also plausibly a real fire-starting tool
/// (striking sparks from flint/stone, or a hard, sharp point for a
/// friction hearth-board) — the same physical object category this
/// codebase already models, not a different one that would need its
/// own unrelated threshold. Kept as a distinct, named predicate (rather
/// than calling `qualifies_for_hunting` directly at the ignition call
/// site) so this reuse reads as a deliberate design choice, not an
/// accidental shared call.
pub fn qualifies_for_fire_starting(props: &materials::MaterialProperties) -> bool {
    qualifies_for_hunting(props)
}

/// Amount of real `ecology::ResourceKind::Wood` consumed from a real
/// `ForagingGrid` patch to supply as a freshly-ignited
/// `ecology::FireGrid` entry's starting fuel (`FireGrid::ignite_at`'s
/// `fuel_amount`) — see [`qualifies_for_fire_starting`]'s doc comment
/// for why the tile's real Wood quantity is the fire's fuel, not a
/// fabricated value. Picked to sit comfortably within a typical placed
/// Wood patch's starting stock (`ForagingConfig::patch_capacity *
/// (0.5..=1.0)`, i.e. `10.0..=20.0` at the default `20.0` capacity)
/// while, combined with `FireConfig::default()`'s
/// `fuel_consumption_per_tick` of `0.01`, keeping a fire burning for a
/// long, easily observable window (~100 ticks at this value) once
/// `region-node`'s per-tick `FireGrid::advance_all` driver is wired up
/// (Task T2.3's thermal-integration half). An uncalibrated placeholder,
/// same documented status as every other constant in this file.
pub const WOOD_FUEL_PER_IGNITION: f32 = 1.0;

/// Durability cost of one real tool-qualified use, applied by
/// [`SimIndividual::wear_held_object`] — this task's real wear
/// mechanism for `materials::MaterialProperties::durability` (a real,
/// already-volume-weighted field — see `materials::interactions::
/// combine`'s own doc comment — that nothing previously read). The two
/// real call sites are [`advance_individual_one_tick`]'s hunting-tool-
/// qualified `Ingest` (`IngestOutcome::tool_assisted_hunt_succeeded`)
/// and [`try_ignite_fire`]'s real ignition; both apply this exact same
/// value, deliberately not two separately-tuned constants, since
/// neither call site has any real data suggesting hunting should wear a
/// tool down faster or slower than fire-starting does.
///
/// **Placeholder, uncalibrated**, same documented status as every
/// other constant in this file (`MINIMUM_HUNTING_SHARPNESS`,
/// `WOOD_FUEL_PER_IGNITION`, `BASE_HUNTED_INGEST_EFFORT_COST`): `0.1`
/// is picked only so a held tool visibly wears down and eventually
/// breaks across a handful of real uses, not calibrated against any
/// particular "how many hunts should a tool survive" design target. At
/// this value, a typical Highland-sourced tool
/// (`ecology::raw_materials::material_range_for`'s own Highland
/// `durability` range of `0.6..0.9` — the terrain most likely to
/// actually qualify for hunting in the first place, per
/// [`MINIMUM_HUNTING_SHARPNESS`]'s doc comment) survives roughly 6-9
/// real tool-qualified uses before breaking.
pub const TOOL_WEAR_PER_USE: f32 = 0.1;

/// Applies one real tool-use's wear to a held object's `durability`.
/// Deliberately a free function over plain `materials::
/// MaterialProperties` values, not a method tied to `SimIndividual` or
/// to any particular action — general enough for any future real
/// tool-consuming call site to reuse unchanged (e.g.
/// SPEC-world-topology-and-seafaring.md's not-yet-built
/// `qualifies_for_sailing` boat-wear hook), the same "one general
/// mechanism, not one hand-written per call site" discipline
/// `materials::apply_effort_multiplier` already models for effort
/// scaling.
///
/// Returns `None` once `wear` drives `durability` to `<= 0.0` (the tool
/// breaks) and `Some` with the reduced value otherwise. The subtraction
/// is clamped at `0.0` before the comparison so this can never produce
/// a negative `durability` — `materials::properties::MaterialProperties`
/// itself would reject one were this to go through `::new` (it
/// deliberately doesn't, to avoid re-validating fields `combine`/
/// `separate` already guaranteed finite and non-negative).
pub fn apply_tool_wear(
    held: materials::MaterialProperties,
    wear: f32,
) -> Option<materials::MaterialProperties> {
    let durability = (held.durability - wear).max(0.0);
    if durability <= 0.0 {
        None
    } else {
        Some(materials::MaterialProperties {
            durability,
            ..held
        })
    }
}

/// Real `energy` cost of one real-distance-unit of a maritime
/// crossing (SPEC-world-topology-and-seafaring.md Decision 2),
/// before any boat discount — see [`SAILING_COST_REDUCTION_FACTOR`]
/// for the held-boat case. **Placeholder, uncalibrated**, same
/// documented status as every other constant in this file
/// (`MINIMUM_HUNTING_SHARPNESS`, `TOOL_WEAR_PER_USE`), but deliberately
/// chosen against one real, load-bearing constraint rather than
/// picked in a vacuum: `BiologicalState::energy_capacity` never
/// exceeds `1.0`, so at `0.05`/distance-unit, any crossing with
/// `distance >= 20.0` costs `>= 1.0` — strictly unaffordable to *any*
/// swimmer regardless of how full their real energy currently is, not
/// merely unlikely. `WorldTopology::diagram_reference`'s own two test
/// distances (`5.0` short, `40.0` long) were chosen specifically to
/// land on opposite sides of this real line: `5.0` costs `0.25`
/// (trivially affordable), `40.0` costs `2.0` (impossible unassisted,
/// twice over) — Decision 2's "short distances are swimmable, long
/// ones aren't because of real energy limits, not an arbitrary
/// threshold" is a direct, checkable consequence of this one number,
/// not an independent assertion.
pub const WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT: f32 = 0.05;

/// How much of [`WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT`]'s real
/// cost a qualifying boat (Decision 3, [`qualifies_for_sailing`]) still
/// has to pay — Decision 3 is explicit that a boat "reduces the cost,
/// it doesn't bypass the check," so this is deliberately not `0.0`.
/// **Placeholder, uncalibrated**, chosen only so that
/// `WorldTopology::diagram_reference`'s `40.0`-distance long crossing
/// (impossible unassisted at full `energy_capacity`, see
/// [`WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT`]'s own doc comment)
/// becomes comfortably affordable with a boat (`2.0 * 0.3 == 0.6`,
/// well under any real individual's `1.0` ceiling) — "substantially
/// reduces," not merely nudges, matching Decision 3's own framing of
/// why a population would ever bother building one.
pub const SAILING_COST_REDUCTION_FACTOR: f32 = 0.3;

/// Real energy cost of crossing a maritime route of `distance` real
/// units, reduced per [`SAILING_COST_REDUCTION_FACTOR`] if
/// `held_object` passes [`qualifies_for_sailing`]. No boolean "can't
/// cross" gate lives here (Decision 2) — this function only ever
/// returns a real cost; whatever calls it decides whether the
/// individual can actually afford that cost out of its own real
/// `energy`.
pub fn maritime_crossing_cost(
    distance: f32,
    held_object: Option<&materials::MaterialProperties>,
) -> f32 {
    let base = distance * WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT;
    if held_object.is_some_and(qualifies_for_sailing) {
        base * SAILING_COST_REDUCTION_FACTOR
    } else {
        base
    }
}

/// Base energy cost of successfully processing (butchering/preparing)
/// a hunted-tier (`ResourceKind::is_hunted`) `Ingest` — the "effort"
/// `materials::apply_effort_multiplier` scales down continuously as a
/// held object's sharpness increases, reusing that already-tested
/// mechanism exactly as it's designed (a base cost scaled by sharpness)
/// rather than inventing a parallel one. This is the "effort scales
/// continuously" half of Task D1.4: a qualifying-but-barely-so tool
/// (sharpness at [`MINIMUM_HUNTING_SHARPNESS`]) still pays most of this
/// cost; a much sharper tool pays close to
/// `materials::ProcessingEffortConfig::default().floor_multiplier`'s
/// fraction of it. Applies to `Carrion` too (also `is_hunted`) even
/// though `Carrion` is never blocked by the hard-fail precondition — "a
/// tool helps scavenging, it just isn't required for it," so a held
/// object's sharpness (any value, not gated by
/// [`qualifies_for_hunting`]) still reduces this cost there, down to
/// `sharpness == 0.0` (no held object) paying the full, undiscounted
/// cost.
///
/// Deliberately kept well below a typical single `Ingest`'s energy
/// payoff: `apply_tick_biology` consumes up to `0.3` units per attempt,
/// and a hunted kind restores `0.12` energy/unit
/// ([`energy_restored_per_unit_food`]), so a typical single successful
/// hunted `Ingest` nets up to `0.036` energy before this cost. `0.01` —
/// this cost's undiscounted ceiling at `sharpness == 0.0` — is smaller
/// than that ceiling, so hunting (once the hard-fail precondition is
/// met) and scavenging both remain net energy-positive across the
/// qualifying-and-above sharpness range; sharper tools just make that
/// gain more efficient, not the difference between gain and loss.
pub const BASE_HUNTED_INGEST_EFFORT_COST: f32 = 0.01;

/// SPEC-thermal-and-shelter.md Task T3.2's cooking mechanism — a
/// fire-proximity-gated transform on an `Ingest` outcome, rides on the
/// existing `Ingest` action (no new `ActionKind`, same discipline as
/// everything else in this file), gated by
/// [`ecology::FireGrid::nearby_fire_remaining_fuel`] at the individual's
/// real position.
///
/// **The two-sided outcome and what it's grounded in.** `Fire` (see
/// `ecology::fire`'s struct definition, read in full before this task
/// started) carries exactly two physical facts: position and
/// `remaining_fuel`. There is no independent "how long has this been
/// burning" field to honestly query — adding one would be fabricating
/// state this task wasn't asked to add, not grounding a mechanism in
/// something real. `remaining_fuel` is therefore the one defensible
/// real signal available: a fresh, well-fed fire (high remaining fuel)
/// burns evenly and is safe to cook over; a fire running low on fuel
/// gutters and flares unevenly as it nears extinguishing (low remaining
/// fuel) — the real, physically-motivated reason low remaining fuel is
/// tied to *higher*, not lower, burn risk here. [`food_burns_near_fire`]
/// implements the resulting curve: burn probability is exactly `0.0` at
/// or above [`COOKING_LOW_FUEL_THRESHOLD`] (cooking near a healthy fire
/// is a safe bonus, not a gamble), rising linearly as remaining fuel
/// drops below it, reaching [`COOKING_MAX_BURN_PROBABILITY`] at
/// `remaining_fuel == 0.0`.
///
/// **Where the randomness comes from.** [`cooking_splitmix64`]/
/// [`cooking_unit_float`] are a local copy of the exact splitmix64-based
/// "looks random, is actually reproducible" approach
/// `ecology::foraging`'s own `splitmix64`/`unit_float` helpers already
/// use for deterministic patch placement (and
/// `applications/experiment-runner`'s own `splitmix64` copy uses for
/// birth-seed derivation) — duplicated here, not imported, per this
/// project's "small helpers are duplicated per-crate, not shared via a
/// new dependency" convention; `ecology`'s copies are private
/// (`fn`, not `pub fn`), so there is no existing `pub` surface
/// `simulation-core` could reach without a new coupling even if it
/// wanted to. The `rand` crate is never used. The seed mixes
/// `tick`/`position.x`/`position.y`/`individual_id` — the same real tick/
/// position/individual-id a caller already has on hand — so the same
/// real tick, position, and individual always produce the same
/// cooked-or-burnt outcome; nothing here reads a wall-clock or any other
/// non-reproducible source.
///
/// **Magnitude.** [`COOKING_BONUS_MULTIPLIER`]/
/// [`COOKING_BURN_PENALTY_MULTIPLIER`] are uncalibrated placeholders,
/// same documented status as every other constant in this file
/// (`BASE_HUNTED_INGEST_EFFORT_COST`, `WOOD_FUEL_PER_IGNITION`, etc.):
/// picked only to make the cooked/burnt outcomes clearly, measurably
/// different from an uncooked `Ingest` in tests, not as a claim about
/// realistic cooking physics.
///
/// Below [`COOKING_LOW_FUEL_THRESHOLD`] remaining fuel, burn probability
/// rises linearly from `0.0` to [`COOKING_MAX_BURN_PROBABILITY`] — see
/// [`food_burns_near_fire`].
pub const COOKING_LOW_FUEL_THRESHOLD: f32 = 0.3;

/// See [`COOKING_LOW_FUEL_THRESHOLD`]'s doc comment — the burn
/// probability ceiling, reached only when a nearby fire's remaining
/// fuel is exactly `0.0` (about to extinguish). Picked well below
/// `1.0` so a dying fire is a real, meaningful risk, not a near-certain
/// ruined meal — an uncalibrated placeholder, same status as every
/// other constant here.
pub const COOKING_MAX_BURN_PROBABILITY: f32 = 0.5;

/// Energy-restoration multiplier applied to a successfully *cooked*
/// `Ingest` (a real `Ingest` near a real lit fire that did not burn —
/// see [`food_burns_near_fire`]) — an uncalibrated placeholder, same
/// status as [`COOKING_LOW_FUEL_THRESHOLD`].
pub const COOKING_BONUS_MULTIPLIER: f32 = 1.5;

/// Energy-restoration multiplier applied to a *burnt* `Ingest` — not
/// zeroed out entirely (charred food is still nominally edible, just
/// much less nourishing than either raw or properly cooked food), per
/// the task's "reduced or zero energy restoration" framing. An
/// uncalibrated placeholder, same status as every other constant here.
pub const COOKING_BURN_PENALTY_MULTIPLIER: f32 = 0.1;

/// Deterministic, non-cryptographic 64-bit mixer — a local copy of
/// `ecology::foraging`'s own private `splitmix64` helper (itself a
/// standard public-domain mixer), duplicated per [`COOKING_LOW_FUEL_THRESHOLD`]'s
/// doc comment rather than shared via a new inter-crate coupling.
fn cooking_splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A value in `0.0..1.0`, derived from `state` via [`cooking_splitmix64`]
/// — same shape as `ecology::foraging`'s private `unit_float` helper.
fn cooking_unit_float(state: &mut u64) -> f32 {
    (cooking_splitmix64(state) % 1_000_000) as f32 / 1_000_000.0
}

/// Whether a real `Ingest` consumed near a real lit fire burns the food
/// rather than cooking it — Task T3.2's two-sided outcome. `remaining_fuel`
/// is the nearby fire's real
/// [`ecology::FireGrid::nearby_fire_remaining_fuel`] reading;
/// `tick`/`position`/`individual_id` seed a deterministic hash (see
/// [`COOKING_LOW_FUEL_THRESHOLD`]'s doc comment) so the same real tick,
/// position, and individual always get the same outcome — no flakiness.
fn food_burns_near_fire(
    remaining_fuel: f32,
    tick: u64,
    position: LocalPosition,
    individual_id: u64,
) -> bool {
    let deficit = (COOKING_LOW_FUEL_THRESHOLD - remaining_fuel).max(0.0);
    let burn_probability = (deficit / COOKING_LOW_FUEL_THRESHOLD) * COOKING_MAX_BURN_PROBABILITY;
    let mut state = tick
        ^ (position.x as u64).wrapping_mul(0x1000_0001)
        ^ (position.y as u64).wrapping_mul(0x2000_0003)
        ^ individual_id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    cooking_unit_float(&mut state) < burn_probability
}

/// This is the real gap-closing task's open design call for
/// `Strike`'s injury amount — `motor::ActionKind::Strike`'s own doc
/// comment explicitly defers "whether a target exists and, if so,
/// calls `social::inflict_injury`" to a tick loop, without specifying
/// a magnitude. Picked against `biology::BiologicalState::health`'s own
/// `0.0..=1.0` scale (same scale `social::interaction`'s own tests use
/// — `inflict_injury(&mut victim, 0.3)` takes a founder from full
/// health to `0.7`): a single hit at this floor (strength `0.0`) is a
/// minor, survivable graze; a few repeated hits are a real threat, not
/// instant death. See [`strike_injury_amount`] for how this combines
/// with [`STRIKE_INJURY_STRENGTH_SCALE`].
///
/// **Re-measured, not just guessed, against a real regression this
/// exact value caused:** an initial guess of `0.05` (plus `0.15` for
/// [`STRIKE_INJURY_STRENGTH_SCALE`]) made `applications/region-node`'s
/// own `a_majority_of_founders_survive_past_the_tick_window_that_
/// previously_killed_them_all` test fail — every founder in a region
/// starts at the exact same tile (`first_passable_tile`), so a
/// `TabularBrain`'s early epsilon-greedy exploration produces heavy
/// mutual `Strike` traffic among a tightly-clustered founding
/// population, and `0.05`/`0.15` made that traffic lethal enough to
/// drop 4 of 5 seeds' majority-survival outcome (`1/5` passing, versus
/// the test's own `>= 3/5` bar) — a real, measured finding, not a
/// hypothetical one. Re-measured by sweeping this constant down
/// (same "measure, don't guess" discipline `region_node_foraging_
/// config`'s own placement-probability doc comment already models):
/// `0.05` → `1/5` seeds surviving, `0.025` → `2/5`, `0.015` → exactly
/// `3/5` (the test's own bare-minimum bar, no spare margin), `0.01` →
/// `5/5` with comfortable margin (`10`-`24` of `20` founders living at
/// tick 2,500 across every seed). `0.01` is kept for that real margin,
/// not the bare-minimum passing value — the same reasoning
/// `region_node_foraging_config` already documents for its own
/// placement-probability pick.
///
/// Still a **placeholder, not fully calibrated** — same documented
/// status every other constant in this file carries
/// (`MINIMUM_HUNTING_SHARPNESS`, `BASE_HUNTED_INGEST_EFFORT_COST`,
/// etc.): this sweep only proves `0.01` doesn't wipe out a founding
/// population through exploration-driven friendly fire, not that it's
/// the "correct" combat magnitude for any particular design goal.
pub const BASE_STRIKE_INJURY_AMOUNT: f32 = 0.01;

/// How much of [`strike_injury_amount`]'s total is additionally scaled
/// by the striker's `biology::Traits::strength` (already clamped to
/// `0.0..=1.0` by `Traits::with_lifespan_range`) — the task's own
/// suggested design: "scaled by the striker's `Traits::strength`." At
/// `strength == 1.0`, a single strike costs
/// `BASE_STRIKE_INJURY_AMOUNT + STRIKE_INJURY_STRENGTH_SCALE == 0.04`
/// of a victim's health — many hits from a single kill against a
/// full-health victim, so `Strike` remains a real but not even close
/// to one-shot-lethal threat across the whole strength range.
/// Re-measured down from an initial `0.15` guess alongside
/// [`BASE_STRIKE_INJURY_AMOUNT`] (kept at the same `3:1` ratio to that
/// constant throughout the sweep) — see that constant's doc comment
/// for the exact measured survival numbers driving this value.
pub const STRIKE_INJURY_STRENGTH_SCALE: f32 = 0.03;

/// Real injury amount a `Strike` from a striker with `striker_strength`
/// (`biology::Traits::strength`) inflicts on its target — see
/// [`BASE_STRIKE_INJURY_AMOUNT`]/[`STRIKE_INJURY_STRENGTH_SCALE`]'s doc
/// comments for the exact reasoning. `striker_strength` is clamped to
/// `0.0..=1.0` here too (defensive — `Traits` itself already clamps it
/// at construction, but this function makes no assumption about its
/// caller's input).
pub fn strike_injury_amount(striker_strength: f32) -> f32 {
    BASE_STRIKE_INJURY_AMOUNT + striker_strength.clamp(0.0, 1.0) * STRIKE_INJURY_STRENGTH_SCALE
}

/// Primary gate for [`strike_damage_multiplier`]: the minimum held-
/// object `materials::MaterialProperties::density` ("mass concentrated
/// into a small volume" — `MaterialProperties::new` derives it as
/// `mass / volume`, never samples it independently; see that
/// constructor's own doc comment) for a `Strike` to count as hitting
/// with a real, concentrated-mass blunt weapon (a compact rock) rather
/// than an unarmed hit, or one with something merely large-for-its-mass
/// (a big piece of wood weighing the same as that rock).
///
/// Checked directly against `ecology::raw_materials::material_range_for`'s
/// real sampled `[mass, volume]` ranges, using each terrain's own
/// *midpoint* mass divided by its midpoint volume as that terrain's
/// "typical object" density — not the full theoretical min/max span,
/// which would overstate typical density because `mass` and `volume`
/// are sampled independently, not as a correlated pair:
///
/// ```text
/// Highland      1.25 / 0.65 = 1.92   <- only terrain clearing 1.6
/// ShallowWater  0.55 / 0.35 = 1.57
/// Grassland     0.50 / 0.40 = 1.25
/// Desert        0.60 / 0.50 = 1.20
/// Coast         0.40 / 0.35 = 1.14
/// Forest        0.60 / 0.75 = 0.80
/// Ice           0.40 / 0.55 = 0.73
/// Wetland       0.25 / 0.35 = 0.71
/// ```
///
/// `1.6` sits just above ShallowWater's typical density (the next-
/// highest terrain), so Highland — "broken/exposed stone," this
/// ecology's own rock tier per `material_range_for`'s doc comment — is
/// the only terrain whose *typical* object clears it.
///
/// **One real, honest difference from [`MINIMUM_HUNTING_SHARPNESS`]'s
/// otherwise-identical calibration shape, worth stating plainly:**
/// sharpness is sampled directly, so a terrain's sampled maximum is a
/// hard ceiling nothing on that terrain can ever exceed — which is why
/// that constant's doc comment can say "never" qualifies for every
/// other terrain. `density` is *derived* from two independently-sampled
/// values, so no terrain is structurally excluded at the extreme tail
/// (a `ShallowWater` object that happens to roll low volume and high
/// mass can still reach a high density). This threshold is chosen
/// against each terrain's *typical* object, not as an absolute
/// terrain-exclusivity guarantee — which matches reality anyway: a rock
/// really is usually the densest thing around, but freak dense
/// driftwood isn't physically impossible.
///
/// **Placeholder, uncalibrated** — same documented status every other
/// threshold in this file carries (`MINIMUM_HUNTING_SHARPNESS`,
/// `MINIMUM_SAILING_BUOYANCY`, etc.).
pub const MINIMUM_STRIKE_WEAPON_DENSITY: f32 = 1.6;

/// Damage multiplier [`strike_damage_multiplier`] applies once a held
/// object clears [`MINIMUM_STRIKE_WEAPON_DENSITY`] — the ceiling this
/// mechanic can ever scale a `Strike` by, so a dense weapon can never
/// make `Strike` damage unbounded. `1.5`: a dense, concentrated-mass
/// object makes a strike meaningfully harder (half again the damage)
/// without escaping `BASE_STRIKE_INJURY_AMOUNT`/
/// `STRIKE_INJURY_STRENGTH_SCALE`'s own already-measured survival
/// calibration (see that constant's doc comment) — at full striker
/// strength, a dense-weapon strike costs `0.04 * 1.5 == 0.06` of a
/// victim's health, still many hits from lethal against a full-health
/// target.
///
/// **Placeholder, uncalibrated**: if this value is ever revisited,
/// re-check it against the same `a_majority_of_founders_survive_past_
/// the_tick_window_that_previously_killed_them_all` canary
/// `BASE_STRIKE_INJURY_AMOUNT` was measured against, the same
/// "measure, don't guess" discipline that constant's own doc comment
/// documents.
pub const DENSE_WEAPON_STRIKE_MULTIPLIER: f32 = 1.5;

/// How much [`strike_injury_amount`]'s output is scaled by whatever the
/// striker currently holds. `1.0` (no change — an unarmed strike, or
/// one with something below [`MINIMUM_STRIKE_WEAPON_DENSITY`], behaves
/// exactly as it did before this mechanic existed) for no held object
/// or an insufficiently dense one; [`DENSE_WEAPON_STRIKE_MULTIPLIER`]
/// once the held object's `density` clears that floor.
///
/// Mirrors [`maritime_crossing_cost`]'s exact shape — a real base value
/// scaled by a held-object-gated factor, the gate expressed via
/// `Option::is_some_and` — applied at the `Strike` call site in
/// [`apply_tick_social_interactions`] rather than folded into
/// `strike_injury_amount` itself, so that function's existing
/// striker-strength-only contract (and its own tests) stay untouched.
pub fn strike_damage_multiplier(held_object: Option<&materials::MaterialProperties>) -> f32 {
    if held_object.is_some_and(|props| props.density >= MINIMUM_STRIKE_WEAPON_DENSITY) {
        DENSE_WEAPON_STRIKE_MULTIPLIER
    } else {
        1.0
    }
}

/// This is the real gap-closing task's open design call for
/// `PhysicalInteraction`'s resource-transfer rule.
/// `motor::ActionKind::PhysicalInteraction`'s own doc comment
/// deliberately carries no "intent to share" payload — it only asserts
/// mutual contact — so the *amount* and *direction* of any resulting
/// transfer has to be a world-side rule, not something read off the
/// action itself.
///
/// Chosen rule (kept deliberately simple, per the task's own guidance):
/// of the two mutually-interacting individuals, whichever currently
/// carries strictly more `biology::BiologicalState::carried_resources()`
/// is the giver, and gives this fraction of their current holdings to
/// the other. A tie (including the common "neither is carrying
/// anything" case) is treated as a legal no-op with nothing to give —
/// same "legal no-op" shape `Grasp` already has for "nothing there to
/// grasp" — rather than forcing an arbitrary direction when there is no
/// real asymmetry to break. `0.5` (an even half-split) is picked over a
/// smaller skimming fraction because `social::transfer_resources`
/// already guarantees exact conservation (nothing is created or
/// destroyed), so a generous, clearly-observable split is the simplest
/// rule that still can't ever imbalance the population's total carried
/// resources.
pub const PHYSICAL_INTERACTION_TRANSFER_FRACTION: f32 = 0.5;

/// Real `VocalSignal` intensity/duration a `Vocalise` action produces —
/// this is the real gap-closing task's open design call for
/// `motor::ActionKind::Vocalise`: that type's own doc comment defers
/// production and propagation to a tick loop (same "world-side rule,
/// not read off the action itself" shape `Strike`'s injury amount and
/// `PhysicalInteraction`'s transfer rule both already have), without
/// specifying a magnitude. Reuses the exact values `applications/
/// experiment-runner`'s own `communication_experiment.rs` already
/// proved out end-to-end in its own standalone harness
/// (`VocalSignal::vocalise(&repertoire, .., 1.0, 5)`) rather than
/// picking fresh, unprecedented numbers — same "measure or reuse,
/// don't invent" discipline this file's other constants document.
pub const VOCALISE_SIGNAL_INTENSITY: f32 = 1.0;

/// See [`VOCALISE_SIGNAL_INTENSITY`]'s doc comment.
pub const VOCALISE_SIGNAL_DURATION_TICKS: u16 = 5;

/// Base predator-attack damage at the least-buffered terrain
/// (`thermal_buffer_coefficient == 1.0`) — Task N2.1
/// (`SPEC-nature-predators-and-nightfall.md`). See
/// [`predator_attack_damage`]'s doc comment for the full per-tile
/// formula. **Documented placeholder, re-measured down from an initial
/// `0.01` guess** (the same order of magnitude as
/// `BASE_STRIKE_INJURY_AMOUNT`) — the same "sweep until the real
/// survival test still passes with margin, don't guess-and-ship"
/// discipline that constant's own doc comment already used for
/// `Strike`. Measured against the real `region-node`
/// `a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all`
/// (a real 5-seed, 2,500-tick sweep): at `0.01` combined with
/// `ecology::PredatorConfig::default()`'s *initial* guess
/// (`spawn_probability_per_night_tick: 0.05`, `max_predators: 8`),
/// survival regressed to `2/5` seeds (down from `5/5` with no
/// predators at all — a real regression, the same class this session
/// hit twice before with tool-gating and `Strike`). After sweeping
/// `PredatorConfig::default()` down to `spawn_probability_per_night_tick:
/// 0.01`/`max_predators: 2` (see that type's own doc comment) *and*
/// this constant down to `0.005`, survival recovered to `4/5` seeds,
/// with comfortable margin on 4 of those 5 (13, 20, 12, and 24 of 20
/// founders living, against a 10-founder bare-minimum threshold) — only
/// the one seed already closest to that threshold before predators
/// existed at all dipped slightly under (`9`/20). Kept at this value,
/// not swept further: `4/5` with that margin profile comfortably clears
/// the test's own `>= 3/5` bar.
pub const BASE_PREDATOR_ATTACK_DAMAGE: f32 = 0.005;

/// Real per-tick damage a live predator inflicts on a living individual
/// it is exactly co-located with (`ecology::PredatorGrid::predator_at`)
/// — Task N2.1's real attack mechanism, routed through the exact same
/// `social::inflict_injury` [`apply_tick_social_interactions`]'s own
/// `Strike` handling already uses ([`apply_tick_predators`]), never a
/// new damage path.
///
/// Scaled by `thermal_buffer_coefficient` (Task N2.2's "shelter's
/// second purpose"): the exact same `geography::TerrainType::
/// thermal_buffer_coefficient()` value `apply_tick_biology`'s thermal-
/// drift step already reuses (see that function's own doc comment) —
/// the spec's own default hypothesis (reuse, don't invent a second
/// `predator_exposure_coefficient`), kept because there is no concrete
/// physical reason this project's terrain set should rank differently
/// for warmth-buffering vs. concealment. Lower coefficient (better-
/// buffered terrain, e.g. Forest at `0.15`) means a proportionally
/// smaller real attack than higher coefficient (exposed terrain, e.g.
/// Ice at `0.9`) — the identical "lower coefficient = smaller effect"
/// direction the thermal-drift formula already encodes for its own
/// effect, applied here to attack magnitude instead of drift magnitude.
///
/// **Deliberate deviation from the spec's literal wording, flagged
/// explicitly per an independent review's finding:**
/// `SPEC-nature-predators-and-nightfall.md`'s Success Criterion 3 and
/// Testing Strategy both say "attack success/frequency," which reads
/// as a probabilistic hit/miss roll. What's actually implemented is
/// continuous damage-magnitude scaling: a predator co-located with a
/// living individual always lands a real hit every such tick: terrain
/// only scales *how much* unavoidable damage it does, never *whether*
/// it connects. This was the simpler, fully deterministic choice
/// (easier to test exactly, no hidden RNG-driven variance in the
/// attack outcome itself — the RNG in this file is reserved for
/// `PredatorGrid`'s own spawn/movement, not attack resolution), and it
/// still delivers the spec's real intent (well-buffered terrain is
/// measurably safer) — but it is a real departure from the literal
/// spec text, not an implementation detail invisible at that level,
/// so it's recorded here rather than left implicit.
pub fn predator_attack_damage(thermal_buffer_coefficient: f32) -> f32 {
    BASE_PREDATOR_ATTACK_DAMAGE * thermal_buffer_coefficient.clamp(0.0, 1.0)
}

/// Independent RNG salt [`apply_tick_predators`] mixes into
/// `(tick, region_id)` before handing the result to
/// `ecology::PredatorGrid::advance_all` as that call's
/// `rng_seed_component` — this crate's own instance of the "own salt
/// constant, never silently correlate with another stream" discipline
/// `ecology::raw_materials`'s module doc already documents, extended
/// here across regions too (two regions ticking at the same real
/// `tick` must not see identical spawn/movement rolls, since
/// `region_id.value()` is also mixed in at each call site).
const PREDATOR_RNG_SALT: u64 = 0x6E69_6768_7466_616C;

/// One region's generated terrain plus its live foraging and
/// raw-material state.
///
/// `raw_materials` is `ecology::RawMaterialGrid` (SPEC-discovery-and-
/// chronicle.md Task D1.1's "raw materials" half) — real, placed
/// `materials::MaterialProperties` objects this crate's `Grasp`/
/// `Release`/`Manipulate` dispatch (see
/// [`advance_individual_one_tick`]) looks up and mutates, replacing the
/// `available`/`adjacent` test-fixture-only parameters
/// [`SimIndividual::apply_grasp_release`]/[`SimIndividual::apply_manipulate`]
/// previously had no real source for.
pub struct RegionRuntime {
    pub map: RegionMap,
    pub food: ForagingGrid,
    pub raw_materials: RawMaterialGrid,
    /// This region's real, dynamically-created lit fires
    /// (SPEC-thermal-and-shelter.md Task T2.2/T2.3) — starts empty
    /// (`FireGrid::new`, not world-gen placement, same as `FireGrid`'s
    /// own doc comment describes) and is only ever populated by a real
    /// `Manipulate`-driven ignition during play (see
    /// `apply_tick_discovery`'s `try_ignite_fire`). Advanced once per
    /// tick by the caller (`region-node`'s `RegionPopulation::
    /// advance_one_tick`, alongside its existing `food.regenerate_all()`
    /// call) — this crate's own tests, which drive `advance_individual_
    /// one_tick` directly without that per-tick driver, therefore leave
    /// a lit fire burning indefinitely for the duration of the test,
    /// which is fine: fuel decay is that caller's responsibility, not
    /// this struct's.
    pub fire: FireGrid,
    /// This region's real, dynamically-created predators
    /// (`SPEC-nature-predators-and-nightfall.md` Task N1.2/N2.1) —
    /// starts empty (`PredatorGrid::new`, not world-gen placement, same
    /// "nothing exists until play creates it" lifecycle `fire` already
    /// has) and is only ever populated/moved/despawned by
    /// `apply_tick_predators`, this crate's own per-tick driver for it
    /// (unlike `food`/`fire`, which need a caller-side per-region
    /// driver because they have no individual-position dependency,
    /// `apply_tick_predators` lives in this crate because advancing a
    /// `PredatorGrid` needs every living individual's real position,
    /// the same population-wide-pass requirement
    /// `apply_tick_social_interactions` already has).
    pub predators: PredatorGrid,
}

/// `region-node`'s real `ForagingConfig`, used by [`RegionRuntime::generate`]
/// instead of `ecology::ForagingConfig::default()`'s shared value.
///
/// Only `placement_probability` differs from the default (0.6 instead
/// of 0.35) — re-measured as part of SPEC-discovery-and-chronicle.md
/// Task D1.4 (tool-gated `Ingest`): that task made `Ingest`-ing a live
/// `AnimalBiomass`/`Fish` patch a hard failure for any individual
/// without a qualifying held object, and no founder brain here has any
/// learned (or reward-shaped) incentive to actually acquire one before
/// hunting — `Grasp`/`Manipulate` carry no immediate biological
/// consequence for `calculate_reward` to reinforce. In practice this
/// means a population's live-hunted-tier patches become mostly-unusable
/// "traps" its forage signal still points toward, not the free bonus
/// energy source `ecology::ForagingConfig::default()`'s own 0.35
/// measurement assumed (that measurement predates tool-gating). This is
/// a real, reusable finding (tool-use acquisition is a hard multi-step
/// exploration problem no brain here currently solves reliably within
/// a few thousand ticks) worth a future dedicated reward-shaping or
/// senses extension, not something to quietly paper over — see
/// `SPEC-discovery-and-chronicle.md`'s own acknowledged "Food/energy
/// gap" open item.
///
/// Re-measured directly (not guessed), re-running `region-node`'s exact
/// 5-seed, 2,500-tick majority-survival check
/// (`a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all`)
/// against the tool-gated tick loop: 0.35 → 0/5 seeds surviving, 0.45 →
/// 2/5, 0.50 → 3/5 (a bare, fragile margin against that test's own "at
/// least 3 of 5" bar), 0.55 → 4/5, 0.60 → 5/5. 0.6 is kept for real
/// margin, not the bare-minimum passing value.
///
/// Deliberately a `RegionRuntime`-local override rather than a change
/// to `ecology::ForagingConfig::default()` itself:
/// `applications/experiment-runner` constructs `ForagingGrid`s straight
/// from that shared default in several of its own, separately-
/// calibrated experiments (e.g. its scarcity/starvation tests expect
/// food to stay scarce enough to actually starve individuals within a
/// bounded tick window) and does not go through
/// `simulation_core::RegionRuntime` at all — raising the shared default
/// would have silently broken that unrelated calibration for a
/// consumer this task has no reason to touch.
fn region_node_foraging_config() -> ForagingConfig {
    ForagingConfig {
        placement_probability: 0.6,
        ..ForagingConfig::default()
    }
}

impl RegionRuntime {
    /// Deterministically generates a region's terrain, an initial
    /// foraging grid, and an initial raw-material grid for it, from the
    /// world seed and region id. Always places the region at
    /// `geography::region_origin` (the flat six-column grid) —
    /// equivalent to `Self::generate_at(seed, region_id, geography::region_origin(region_id))`.
    pub fn generate(seed: u64, region_id: RegionId) -> Self {
        Self::from_map(generate_region(seed, region_id), seed)
    }

    /// Same as [`generate`](Self::generate), but with the region's
    /// global origin supplied directly instead of always
    /// `geography::region_origin` — the gameplay-terrain sibling of
    /// `geography::generate_region_at`, needed so a `--topology=diagram`
    /// deployment's actual simulated terrain agrees with both its real
    /// `WorldTopology` adjacency and the frontend map's visual
    /// placement, instead of always silently using the flat six-column
    /// grid underneath whatever topology is configured.
    pub fn generate_at(seed: u64, region_id: RegionId, origin: geography::GlobalPosition) -> Self {
        let map = generate_region_at(
            seed,
            region_id,
            origin,
            &geography::NoiseConfig::default(),
            &geography::TerrainThresholds::default(),
        );
        Self::from_map(map, seed)
    }

    /// Shared by [`generate`](Self::generate)/[`generate_at`](Self::generate_at):
    /// everything past terrain generation (foraging/raw-material grids,
    /// fire, predators) only ever depends on the already-generated
    /// `RegionMap`, never on how its origin was chosen.
    fn from_map(map: RegionMap, seed: u64) -> Self {
        let food = ForagingGrid::generate(&map, &region_node_foraging_config(), seed);
        let raw_materials = RawMaterialGrid::generate(&map, &RawMaterialConfig::default(), seed);
        let fire = FireGrid::new(FireConfig::default());
        let predators = PredatorGrid::new(PredatorConfig::default());
        Self {
            map,
            food,
            raw_materials,
            fire,
            predators,
        }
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
    /// This individual's current orientation — the real behavioral
    /// state `motor::ActionKind::Rotate` was missing (that action was
    /// already real and brain-selectable, and already legal per
    /// `motor::evaluate_action_with`, but with nothing anywhere to
    /// record a resulting orientation, choosing it was indistinguishable
    /// from `NoOp`). Grouped with `position`-category state, not
    /// `BiologicalState` — facing is a fact about which way an
    /// individual is pointed, not about its body, the same distinction
    /// `position` itself already draws.
    ///
    /// Private (unlike `position`, which is a plain `pub` field):
    /// mutated only by [`advance_individual_one_tick`]'s real `Rotate`
    /// handling, via a direct field write immediately alongside that
    /// same function's `last_action` assignment — the same "direct
    /// write from the one real tick-loop caller" shape `last_action`/
    /// `last_reward` already use. `Rotate` needs no legality
    /// re-derivation the way `Grasp`/`Release`/`Manipulate` do (unlike
    /// `held_object`'s gated mutators): `motor::evaluate_action_with`
    /// already treats `Rotate` as unconditionally legal for a living
    /// individual, so there is no deeper world-state precondition here
    /// to re-check.
    ///
    /// Defaults to `Direction::North` in [`SimIndividual::new`] — an
    /// arbitrary but fixed starting orientation. There is no real
    /// "which way was I facing" fact for a founder/newborn that has
    /// never yet chosen a real `Rotate`, so any single fixed default is
    /// as honest as any other; `North` is picked only because it's
    /// `Direction`'s first-declared variant, not for any physical
    /// reason.
    ///
    /// **Not persisted across a checkpoint restart** — same accepted-
    /// limitation category `interaction_history`/`pending` already
    /// carry (see those fields' own doc comments): every real call site
    /// constructing a `SimIndividual` (`generate_population`,
    /// `applications/region-node`'s founder/newborn/checkpoint-restore
    /// construction) gets this same fixed default, never a restored
    /// value, because `persistence::IndividualRecord` has no `facing`
    /// field. This is the deliberate, lower-risk choice over adding one:
    /// `facing` is freshly-created-per-tick state (the same category
    /// `last_action`/`last_reward` already are, not learned/accumulated
    /// state like `associative_memory`), so losing it across a restart
    /// is a narrower, not incorrect, limitation — a restored individual
    /// simply starts again at the same default every freshly-constructed
    /// individual already uses, the exact same tradeoff
    /// `interaction_history`'s own doc comment already accepts. Adding
    /// `facing` to `IndividualRecord` instead would mean threading a new
    /// field through every one of that struct's many real construction
    /// call sites workspace-wide (`region-node`, `observatory-api`,
    /// `migration`'s own test fixtures — not just this crate) plus a new
    /// versioned fallback shape in `persistence::checkpoint` (the exact
    /// precedent `BiologicalStateV1`/`IndividualRecordV2` already set for
    /// `energy_capacity`): a real but disproportionate cost for state
    /// this task's own spec frames as conditional in the first place
    /// ("if it needs to survive a checkpoint/migration round-trip").
    facing: Direction,
    /// What this individual is currently holding, if anything —
    /// SPEC-discovery-and-chronicle.md's held-object slot (Task D1.2).
    /// Real `materials::MaterialProperties`, never a `ToolKind` enum
    /// (per the spec's Code Style: "physical properties only, no
    /// semantic shortcut"). Deliberately a single `Option`, not a
    /// `Vec` — the spec and task both use singular "the held slot"
    /// language, i.e. an individual holds at most one object at a
    /// time; a second `Grasp` while already holding something simply
    /// overwrites the slot (see [`apply_grasp_release`]'s doc comment)
    /// rather than stacking, since there is no inventory concept here.
    ///
    /// Deliberately **private**: the only ways code outside this module
    /// can populate it with a *new* value during a live tick are
    /// [`apply_grasp_release`] (a fresh `Grasp`) and [`apply_manipulate`]
    /// (replacing it with the result of combining it with an adjacent
    /// object), both of which only write it after re-deriving the
    /// action's legality themselves via `motor::evaluate_action_with`
    /// — there is no public setter that takes a `MaterialProperties`
    /// value directly, so there is no backdoor "just set the slot"
    /// path for this crate's own callers (`region-node`,
    /// `experiment-runner`) to accidentally take. [`SimIndividual::new`]
    /// and checkpoint restore (`applications/region-node`'s
    /// `record_to_individual`) may still construct an individual with
    /// a non-`None` starting value — that's reconstructing previously
    /// legitimate state (it was set via a real `Grasp` before the
    /// checkpoint was written), not a live-tick mutation, the same way
    /// `biology`/`traits`/`brain` are restored wholesale rather than
    /// re-derived through their own gated mutators.
    held_object: Option<materials::MaterialProperties>,
    /// Bounded log of this individual's real `Strike`/
    /// `PhysicalInteraction` consequences (`social::InteractionHistory`
    /// — already real and tested in `crates/social`, just never fed by
    /// a live tick loop before this). Mutated *only* by
    /// [`apply_tick_social_interactions`], the single gated point where
    /// a real `social::inflict_injury`/`social::transfer_resources` call
    /// actually lands — same "private field, single gated mutation
    /// point" discipline `held_object` already uses.
    ///
    /// **Not persisted across a checkpoint restart** — same accepted-
    /// limitation category `pending` already has (see
    /// `applications/region-node`'s `record_to_individual`, which always
    /// passes `None` for `pending` on restore): [`SimIndividual::new`]
    /// always receives this as an explicit, caller-supplied starting
    /// value, but every real call site in this codebase today
    /// (`generate_population`, `applications/region-node`'s founder/
    /// newborn/checkpoint-restore construction) passes a fresh, empty
    /// history, never a restored one. A population's interaction history
    /// therefore resets to empty on every restart — narrower, not
    /// incorrect (a past interaction that already happened did happen;
    /// this binary just no longer remembers it after a restart), the
    /// same honest tradeoff `RegionPopulation::pregnancies`/
    /// `death_ticks`/`event_log` already accept for the same reason.
    interaction_history: InteractionHistory,
    /// The `motor::ActionKind` this individual chose on its most
    /// recently completed [`advance_individual_one_tick`] call, or
    /// `None` if it was already dead when that tick started (and is
    /// therefore reset to `None`, not left stale from an earlier tick —
    /// see that function's dead-individual early return).
    ///
    /// Exists *only* so [`apply_tick_social_interactions`] — which must
    /// run as a separate pass over the whole population, since
    /// `advance_individual_one_tick` structurally only ever sees one
    /// individual plus shared terrain/foraging state, never another
    /// individual (see that function's own doc comment) — can learn
    /// what each individual chose this tick without this crate needing
    /// to thread the action through `TickOutcome` and back out again.
    /// Always recomputed fresh every tick; never part of
    /// [`SimIndividual::new`]'s parameters (there is no sensible
    /// "restored" value — a newly-constructed individual hasn't chosen
    /// an action yet) and never persisted.
    last_action: Option<ActionKind>,
    /// This tick's real `biology::calculate_reward` result for this
    /// individual's own `BiologicalDelta`, computed inside
    /// [`advance_individual_one_tick`] — `0.0` if this individual was
    /// already dead when this tick started (never computed at all, see
    /// that function's dead-individual early return; a corpse has no
    /// real reward to report, and `0.0` is the same honest "no real
    /// change occurred" value `calculate_reward` itself returns for a
    /// dead individual — see `crates/communication`'s own
    /// `a_dead_individual_produces_no_reward_change...` test).
    ///
    /// Exists *only* so [`apply_tick_communication`] — which, like
    /// [`apply_tick_social_interactions`], must run as its own
    /// population-wide pass after every individual's own tick has
    /// already completed — can look up "what real outcome did this
    /// listener experience this tick" without this crate needing to
    /// thread reward through `TickOutcome` and back out again. Same
    /// "always recomputed fresh, never part of `new`'s parameters, never
    /// persisted" discipline as `last_action`.
    last_reward: f32,
    /// This individual's own real, learned signal/outcome associations
    /// (`memory::AssociativeMemory` — SPEC-communication-social.md
    /// §26.3, already real and tested in `crates/communication`/
    /// `crates/memory`, just never fed by a live tick loop before this).
    /// Mutated *only* by [`apply_tick_communication`], the single gated
    /// point where a real `communication::observe_signal_outcome` call
    /// actually lands — same "private field, single gated mutation
    /// point" discipline `held_object`/`interaction_history` already
    /// use.
    ///
    /// Unlike `interaction_history`, this field IS meant to be persisted
    /// across a checkpoint restart (`applications/region-node`'s own
    /// design decision — see that binary's `individual_to_record`/
    /// `record_to_individual` doc comments): learned associative memory
    /// is genuinely-earned long-term state, not a rolling log of past
    /// events, so `persistence::IndividualRecord::associative_memory`
    /// (which has existed in the checkpoint format since before this
    /// task) is now actually round-tripped through this field instead of
    /// always being a fresh, empty placeholder.
    associative_memory: memory::AssociativeMemory,
    /// The last real `tick` on which [`apply_tick_imitation`] actually
    /// called `social::imitate` with this individual as the *observer*
    /// — `None` if that has never happened. Exists *only* to let
    /// [`apply_tick_imitation`] enforce [`IMITATION_COOLDOWN_TICKS`]:
    /// see that constant's own doc comment for the real, measured
    /// reason a per-observer cooldown exists at all (every single
    /// `social::imitate` call is a terminal pseudo-experience, which
    /// wipes this individual's real SARSA(λ) eligibility traces — see
    /// `brain_tabular::TabularBrain::learn`'s own terminal-transition
    /// handling — so firing on every tick a salient demonstration is
    /// nearby, with no spacing at all, was measured to repeatedly
    /// sever a population's own real multi-step credit assignment
    /// before it could ever propagate). Same "always recomputed fresh,
    /// never part of `new`'s parameters, never persisted across a
    /// checkpoint restart" discipline as `last_action`/`last_reward` —
    /// a corpse's stale cooldown timestamp is harmless (a dead
    /// individual is never an observer again), so unlike those two
    /// fields this one is deliberately *not* reset to `None` on death;
    /// there is no live behavior left for a stale value to corrupt.
    last_imitation_tick: Option<u64>,
}

impl SimIndividual {
    /// Constructs a `SimIndividual` with an explicit starting
    /// `held_object` — `None` for every fresh founder/newborn (nothing
    /// has been grasped yet), or a restored value when reconstructing
    /// one from a checkpoint's `IndividualRecord`. See `held_object`'s
    /// field doc for why this is the only non-gated way to set it.
    /// `interaction_history` follows the same shape but, unlike
    /// `held_object`, is never actually restored from a checkpoint
    /// today — see that field's own doc comment for why every real
    /// call site still passes a fresh, empty history. `associative_memory`
    /// follows the `held_object` shape instead: a real call site may
    /// (and, in `applications/region-node`'s checkpoint-restore path,
    /// does) pass a previously-learned value rather than always a fresh
    /// one — see that field's own doc comment.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: IndividualId,
        region: RegionId,
        position: LocalPosition,
        traits: biology::Traits,
        biology: BiologicalState,
        brain: Box<dyn Brain>,
        pending: Option<Pending>,
        spatial_memory: memory::SpatialMemory,
        held_object: Option<materials::MaterialProperties>,
        interaction_history: InteractionHistory,
        associative_memory: memory::AssociativeMemory,
    ) -> Self {
        Self {
            id,
            region,
            position,
            traits,
            biology,
            brain,
            pending,
            spatial_memory,
            facing: Direction::North,
            held_object,
            interaction_history,
            last_action: None,
            last_reward: 0.0,
            associative_memory,
            last_imitation_tick: None,
        }
    }

    /// This individual's current orientation. Read access is
    /// unrestricted, same as `held_object` — only
    /// [`advance_individual_one_tick`]'s real `Rotate` handling may
    /// write a new value (see `facing`'s field doc).
    pub fn facing(&self) -> Direction {
        self.facing
    }

    /// What this individual is currently holding, if anything. Read
    /// access is unrestricted — only *writing a new value* during a
    /// live tick is gated (see `held_object`'s field doc).
    pub fn held_object(&self) -> Option<materials::MaterialProperties> {
        self.held_object
    }

    /// This individual's real, bounded log of past `Strike`/
    /// `PhysicalInteraction` consequences. Read access is unrestricted,
    /// same as `held_object` — only [`apply_tick_social_interactions`]
    /// may append a new record (see `interaction_history`'s field doc).
    pub fn interaction_history(&self) -> &InteractionHistory {
        &self.interaction_history
    }

    /// This individual's real, learned signal/outcome associations.
    /// Read access is unrestricted, same as `held_object`/
    /// `interaction_history` — only [`apply_tick_communication`] may
    /// record a new observation (see `associative_memory`'s field doc).
    pub fn associative_memory(&self) -> &memory::AssociativeMemory {
        &self.associative_memory
    }

    /// Applies `Grasp`/`Release`'s mechanical consequence to this
    /// individual's held-object slot. This is the *only* function
    /// anywhere that may populate `held_object` with a freshly-grasped
    /// value during a live tick (see the field's doc comment) — it
    /// enforces that by re-deriving the action's legality itself via
    /// `motor::evaluate_action_with` before touching the slot, rather
    /// than trusting a caller's claim that a `Grasp`/`Release` action
    /// was already evaluated elsewhere. If `intent` isn't legal (e.g.
    /// this individual is dead), the slot is left completely untouched
    /// and the error is returned, exactly like every other motor
    /// action's failure mode.
    ///
    /// `available` stands in for "a raw-material object with these
    /// properties was adjacent and graspable." There is deliberately
    /// no real environmental raw-material-placement system this
    /// function can query yet — `ecology::ForagingGrid` only knows
    /// about food, not loose material objects, and building that
    /// placement system is its own, separate, not-yet-built follow-up
    /// task (SPEC-discovery-and-chronicle.md's Task D1.1's "raw
    /// materials" half / Open Question). This function's signature is
    /// written so that once that system exists, a caller supplies its
    /// real lookup result as `available` instead of a test fixture
    /// value — nothing about this gate needs to change. `Grasp` with
    /// `available == None` (nothing was actually there to grasp) is
    /// still a *legal* action — it just has no effect on the slot,
    /// which already holds whatever it held before.
    ///
    /// `Release` always clears the slot to `None` when legal,
    /// regardless of `available` — "back to the environment" is this
    /// task's documented scope boundary too: there is nowhere real to
    /// place a released object back into yet (same missing placement
    /// system), so the object is simply dropped rather than tracked
    /// anywhere, which is honest about what's actually implemented
    /// rather than faking a destination for it.
    pub fn apply_grasp_release(
        &mut self,
        intent: ActionIntent,
        region: &RegionMap,
        config: &MotorConfig,
        available: Option<materials::MaterialProperties>,
    ) -> Result<LocalPosition, ActionError> {
        let resulting_position = evaluate_action_with(
            intent,
            self.biology.is_alive(),
            self.position,
            region,
            config,
        )?;
        match intent.kind {
            ActionKind::Grasp => {
                if let Some(props) = available {
                    self.held_object = Some(props);
                }
            }
            ActionKind::Release => {
                self.held_object = None;
            }
            _ => {}
        }
        Ok(resulting_position)
    }

    /// Applies `Manipulate`'s real mechanical consequence —
    /// `motor::ActionKind::Manipulate`'s doc comment anticipates this
    /// exact wiring: "a tick loop with access to
    /// `materials::interactions` decides the actual physical
    /// consequence." This is purely that wiring, not new physics: on
    /// success, with both a held object and an `adjacent` one present,
    /// it calls `materials::interactions::combine` — the already-
    /// tested, already-correct function — and does nothing else to its
    /// output (Task D1.3's regression-proof requirement: the result
    /// must be bit-for-bit what `combine` already produces in
    /// isolation).
    ///
    /// Design decision — what a successful combine does to the held
    /// slot: `held_object` becomes the combined result, and the
    /// `adjacent` object is consumed conceptually (it does not appear
    /// anywhere afterward). This is the physically sensible choice
    /// given what this codebase actually has: there is still no real
    /// environmental "loose adjacent object" system (same honest scope
    /// line `apply_grasp_release`'s `Release` already draws for "back
    /// to the environment") for a *second* output slot to live in, and
    /// an individual only has one hand's worth of held-object state to
    /// begin with (see `held_object`'s field doc: singular, not a
    /// `Vec`). Producing one combined object that replaces what was
    /// held is also the real-world intuition `combine`'s own doc
    /// comment already encodes (attaching a sharp edge to a shaft
    /// yields one spear, not a spear plus a leftover edge) — so this
    /// function doesn't invent a new rule, it just stops short of
    /// pretending a second output has anywhere to go.
    ///
    /// `adjacent` stands in for "a raw-material (or previously
    /// combined) object was adjacent and reachable," exactly the same
    /// honest stand-in role `apply_grasp_release`'s `available`
    /// parameter plays for "something graspable was adjacent" — see
    /// that method's doc comment for why there is no real
    /// environmental lookup yet. `Manipulate` is still legal with
    /// nothing held, nothing adjacent, or both: it simply has no
    /// physical effect in those cases
    /// ([`ManipulateOutcome::NoCombination`]), the same "legal no-op"
    /// shape `Grasp` already has for "nothing there to grasp."
    ///
    /// **`separate`'s trigger, symmetric with `combine`'s:** held +
    /// adjacent both present combines (above); held present with
    /// **nothing** adjacent — `combine`'s own "nothing to combine with"
    /// case, previously just a no-op — now splits the held object via
    /// `materials::interactions::separate(held, SEPARATE_FRACTION)`
    /// instead, provided `held.mass >= MINIMUM_SEPARATION_MASS` (see
    /// that constant's doc comment for why a floor exists). The two
    /// consequences are mutually exclusive by construction of the
    /// `(held, adjacent)` match below, not by an extra priority check:
    /// `adjacent` can never be both `Some` and `None` in the same call,
    /// so there is no case where both combine and separate could apply
    /// and one has to be chosen over the other. `self.held_object`
    /// becomes the kept half; the other half has nowhere to live in
    /// this function (same single-slot, no environmental-placement
    /// scope line `apply_grasp_release`'s `Release` and this function's
    /// own `combine` case already draw) — it is returned via
    /// [`ManipulateOutcome::Separated`] for a caller
    /// (`apply_tick_discovery`) to place back into the real
    /// environment, exactly how `Release` already hands its dropped
    /// object back.
    pub fn apply_manipulate(
        &mut self,
        intent: ActionIntent,
        region: &RegionMap,
        config: &MotorConfig,
        adjacent: Option<materials::MaterialProperties>,
    ) -> Result<ManipulateOutcome, ActionError> {
        evaluate_action_with(
            intent,
            self.biology.is_alive(),
            self.position,
            region,
            config,
        )?;
        if !matches!(intent.kind, ActionKind::Manipulate) {
            return Ok(ManipulateOutcome::NoCombination);
        }
        match (self.held_object, adjacent) {
            (Some(held), Some(adjacent)) => {
                let combined = materials::interactions::combine(held, adjacent);
                self.held_object = Some(combined);
                Ok(ManipulateOutcome::Combined(combined))
            }
            (Some(held), None) if held.mass >= MINIMUM_SEPARATION_MASS => {
                let (kept, released) = materials::interactions::separate(held, SEPARATE_FRACTION)
                    .expect("SEPARATE_FRACTION is a fixed constant in the open interval (0, 1)");
                self.held_object = Some(kept);
                Ok(ManipulateOutcome::Separated { kept, released })
            }
            _ => Ok(ManipulateOutcome::NoCombination),
        }
    }

    /// Applies real tool-use wear to this individual's held object —
    /// the single gated mutation point for wear, same "single gated
    /// mutation point" discipline `held_object`'s own field doc
    /// documents for every other write to this slot. Called by
    /// [`advance_individual_one_tick`] after a real hunting-tool-
    /// qualified `Ingest` (`IngestOutcome::tool_assisted_hunt_succeeded`)
    /// and by [`try_ignite_fire`] after a real fire-starting ignition —
    /// see [`TOOL_WEAR_PER_USE`]'s doc comment for the shared magnitude
    /// both call sites apply. A no-op if nothing is currently held.
    ///
    /// **Design call: a broken tool is destroyed, not dropped back into
    /// the environment.** `Release`/`Manipulate`'s `separate` both
    /// reuse `RawMaterialGrid::place_at`'s "lost and found" placement
    /// for an object a *living* individual deliberately lets go of —
    /// but `qualifies_for_hunting`/`qualifies_for_fire_starting` never
    /// check `durability` at all (by design, see their own doc
    /// comments), so a durability-`0.0` object placed back into the
    /// world would still *pass* either check if another individual
    /// grasped it, and would then immediately break again on its very
    /// next real use — an indefinitely re-graspable "broken" tool is a
    /// worse, more confusing inconsistency than a tool that simply
    /// stops existing once it physically can't be used any further. No
    /// durability floor is added to either `qualifies_for_*` predicate
    /// to compensate: removing the object from `held_object` entirely
    /// is sufficient on its own to make `qualifies_for_hunting` fail on
    /// the next attempt (`None.map(..)` already defaults to `false` —
    /// see `apply_tick_biology`'s `may_ingest` derivation), so there is
    /// no real behavior gap a floor would need to close.
    pub fn wear_held_object(&mut self, wear: f32) {
        if let Some(held) = self.held_object {
            self.held_object = apply_tool_wear(held, wear);
        }
    }
}

/// What a `Manipulate` action actually did, once evaluated through
/// [`SimIndividual::apply_manipulate`] — the real, observable state
/// change a later chronicle task (`SPEC-discovery-and-chronicle.md`'s
/// D2.2, detecting `CraftedObject` events) reads, per Task D1.3's
/// acceptance criteria. `NoCombination` covers every legal case with
/// nothing to combine or split (nothing held and nothing adjacent, an
/// action other than `Manipulate`, or a held object under
/// [`MINIMUM_SEPARATION_MASS`] with nothing adjacent); `Combined`
/// carries the exact value `materials::interactions::combine`
/// produced, which is also the new value of `held_object`; `Separated`
/// carries both real halves `materials::interactions::separate`
/// produced when held-but-nothing-adjacent was the case instead. The
/// three are mutually exclusive by construction of the `(held,
/// adjacent)` precondition each one matches — see
/// `apply_manipulate`'s match arms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ManipulateOutcome {
    NoCombination,
    Combined(materials::MaterialProperties),
    /// `Manipulate`'s `separate` consequence: `held` was `Some` and
    /// `adjacent` was `None` and `held.mass >= MINIMUM_SEPARATION_MASS`
    /// — see [`SimIndividual::apply_manipulate`]'s doc comment. `kept`
    /// is the half that remains `held_object`; `released` is the half
    /// a caller is responsible for placing back into the environment
    /// (`apply_tick_discovery` does this via `RawMaterialGrid::place_at`,
    /// the same "lost and found" placement `Release` already uses).
    Separated {
        kept: materials::MaterialProperties,
        released: materials::MaterialProperties,
    },
}

/// The first passable tile in a region, scanning from `(0, 0)`
/// row-major. Deterministic (same region always yields the same tile),
/// but concentrated at whatever corner the scan happens to reach
/// first — almost always the region's actual edge, since `(0, 0)`
/// itself is on the boundary. No longer used for founder/newborn
/// placement (see [`central_passable_tile`]'s own doc comment for
/// why) — kept for any caller that genuinely wants "some deterministic
/// passable tile," not a central one.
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

/// The passable tile closest to a region's geometric center, used as
/// every founder's (and newborn's) starting position.
///
/// Replaces [`first_passable_tile`] for this purpose — that function's
/// `(0, 0)`-row-major scan almost always lands on the region's literal
/// edge (`(0, 0)` is itself a boundary corner), which was harmless
/// before `SPEC-colonization-and-migration.md` wired real cross-region
/// migration, but became a real, measured problem once it did: a live
/// 6-region deployment showed every founder in a region starting
/// already standing at a legal crossing point, and a large,
/// uncoordinated fraction of them wandering across it within the first
/// few ticks — one real tick loop observed three of six regions
/// reduced to zero population within 5 ticks, permanently (an empty
/// region has nothing left to ever repopulate it). Starting at the
/// center instead means a founder's first real `Move` toward any
/// boundary takes many real ticks to arrive, by which point real
/// learning/dispersal (not a simultaneous edge-standing coincidence)
/// is what actually drives any real migration.
///
/// Searches outward in expanding square rings (Chebyshev distance)
/// from `(REGION_SIZE / 2, REGION_SIZE / 2)`, each ring scanned in a
/// fixed, deterministic order — same region always yields the same
/// tile, and the result is never farther from center than the nearest
/// real passable tile actually is.
pub fn central_passable_tile(region: &RegionMap) -> LocalPosition {
    let center_x = (REGION_SIZE / 2) as i64;
    let center_y = (REGION_SIZE / 2) as i64;
    let max_radius = REGION_SIZE as i64;
    for radius in 0..=max_radius {
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                // Only the current ring's boundary — interior offsets
                // were already covered by a smaller `radius` on an
                // earlier iteration of the outer loop.
                if dx.abs().max(dy.abs()) != radius {
                    continue;
                }
                let x = center_x + dx;
                let y = center_y + dy;
                if x < 0 || y < 0 || x >= REGION_SIZE as i64 || y >= REGION_SIZE as i64 {
                    continue;
                }
                let (x, y) = (x as u32, y as u32);
                if region.tile_at(x, y).terrain.is_passable() {
                    return LocalPosition { x, y };
                }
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
///
/// `internal[7]` (`pain`) is a deliberate judgment call: `pleasure` is
/// left observation-free (reward-only, via `calculate_reward`'s
/// existing `pleasure_change` term — see `apply_tick_biology`'s doc
/// comment on both new triggers) because `senses::INTERNAL_LEN` had
/// exactly one free slot left (indices 0-6 were already spoken for),
/// and giving a brain a direct, cheap, already-real "I am currently
/// hurt" signal is the more clearly justified use of that one slot: it
/// lets a brain learn to flee/avoid *during* an ongoing threat (e.g. a
/// predator or hostile neighbour still nearby), not only after the fact
/// via reward on the next tick. `pleasure` growing `INTERNAL_LEN` by a
/// slot of its own would ripple into every brain architecture's fixed
/// input dimension and persisted snapshot shape — out of this batch's
/// scope (see `simulation-core`'s own "no drive-by refactors" review
/// discipline) for a signal that already reaches learning through
/// reward regardless.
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
    internal[7] = biology.pain();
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

/// How much food one `Ingest` attempt requests from a patch (`food.
/// consume_at_with_kind(.., INGEST_ATTEMPT_AMOUNT)`). Named (not an
/// inline literal) because [`IngestOutcome::drove_to_exactly_zero`]'s
/// derivation needs to compare the amount actually consumed against
/// exactly this requested amount — see that field's doc comment.
const INGEST_ATTEMPT_AMOUNT: f32 = 0.3;

/// What one call to [`apply_tick_biology`] actually did to `food` and
/// `biology` this tick — SPEC-discovery-and-chronicle.md's gap-closing
/// task (D1-D3 wired the mechanics and chronicle's detection functions,
/// but nothing yet fed real per-tick facts between them): `chronicle::
/// IndividualSnapshot`/`chronicle::HarvestVisit` need exactly these
/// facts, and `f32`-only (the previous return type) couldn't carry any
/// of them. Every field is a plain fact this function itself already
/// computes while applying the tick — nothing is re-derived by a
/// caller from richer state it shouldn't need to see.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct IngestOutcome {
    /// Amount of food actually consumed this tick (`0.0` if none —
    /// dead, no `Ingest`, no patch here, or a hard-failed tool-gated
    /// hunt attempt).
    pub consumed: f32,
    /// The `ResourceKind` actually consumed, if `consumed > 0.0`.
    /// Deliberately `None` (not "whatever kind was peeked") when
    /// nothing was actually consumed — mirrors the existing `kind.
    /// filter(|_| consumed > 0.0)` idiom this function already used
    /// before this struct existed, so "a kind was here" and "a kind
    /// was eaten" stay distinguishable.
    pub kind: Option<ResourceKind>,
    /// This attempt was a successful `Ingest` of a *live* hunted
    /// `ResourceKind` (`AnimalBiomass`/`Fish`,
    /// `requires_tool_to_acquire() == true`) — which, by construction
    /// of the hard-fail precondition below, only ever happens while
    /// holding a qualifying tool. `false` on a hard-failed attempt
    /// (`consumed == 0.0`) and on any non-live-hunted kind (gathered,
    /// or `Carrion` — scavenging is reported separately, see
    /// [`scavenged_carrion`](Self::scavenged_carrion)), even though
    /// `Carrion` is also hunted-tier.
    pub tool_assisted_hunt_succeeded: bool,
    /// This attempt successfully `Ingest`-ed `ResourceKind::Carrion` —
    /// never requires a tool, so this can be `true` with or without one
    /// held.
    pub scavenged_carrion: bool,
    /// Whether this visit's real consumption left the patch at exactly
    /// `0.0` — derived from `ResourcePool::consume`'s own documented
    /// semantics (requesting more than remaining stock caps the actual
    /// amount removed at exactly what was left): `consumed > 0.0 &&
    /// consumed < INGEST_ATTEMPT_AMOUNT` means the request was capped,
    /// i.e. the patch had less than `INGEST_ATTEMPT_AMOUNT` left and is
    /// now at exactly `0.0`. (The one theoretical edge case this can't
    /// distinguish — a patch whose remaining stock happens to equal
    /// `INGEST_ATTEMPT_AMOUNT` exactly, which would also reach `0.0`
    /// but report `consumed == INGEST_ATTEMPT_AMOUNT` — is a
    /// zero-probability floating-point coincidence against this
    /// project's continuously-randomized patch quantities, not a
    /// reachable real case.) Always `false` when `consumed == 0.0`.
    pub drove_to_exactly_zero: bool,
    /// This attempt was a successful `Ingest` (`consumed > 0.0`) made
    /// near a real lit fire that did *not* burn the food —
    /// `SPEC-thermal-and-shelter.md` Task T3.2's cooking bonus was
    /// applied. Mutually exclusive with [`burnt`](Self::burnt); both
    /// `false` when no fire was near, or nothing was consumed. See
    /// [`food_burns_near_fire`]'s doc comment for the real mechanism.
    pub cooked: bool,
    /// This attempt was a successful `Ingest` made near a real lit fire
    /// that *did* burn the food — Task T3.2's burn penalty was applied
    /// instead of the cook bonus. Mutually exclusive with
    /// [`cooked`](Self::cooked).
    pub burnt: bool,
    /// This exact call's `apply_thirst_consequences` step was the one
    /// that drove `health` to `0.0` and killed the individual — the
    /// direct, non-inferred signal `chronicle::infer_death_cause` needs
    /// to tag `DeathCause::Dehydration`, mirroring `recently_attacked_
    /// by_predator`'s own "direct fact, not inference" shape for
    /// `DeathCause::Predation`. See [`apply_thirst_consequences`]'s own
    /// doc comment for exactly what this does and doesn't claim.
    pub dehydration_fatal: bool,
}

/// Applies one tick's passive drift (hunger/energy *and*, per
/// `SPEC-thermal-and-shelter.md` Task T1.3, body temperature toward
/// `ambient_temperature`), `Ingest` consequences (if the action was
/// `Ingest` and a real food patch is at `position`),
/// starvation/exhaustion and hypothermia/hyperthermia consequences, and
/// ageing. Returns an [`IngestOutcome`] capturing the real facts a
/// chronicle-detection caller needs (amount consumed, which kind,
/// whether it was a tool-assisted hunt or a carrion scavenge, whether
/// this visit emptied the patch) — see that struct's doc comment.
///
/// `ambient_temperature`/`thermal_buffer_coefficient` are the caller's
/// real per-tile lookup — `geography::Tile.temperature` at the
/// individual's current position and
/// `geography::TerrainType::thermal_buffer_coefficient()` for that same
/// tile's terrain — this function has no `RegionMap` access of its own,
/// same "caller supplies the real environmental lookup" shape `food`
/// already has.
///
/// `held_object`, if any, is the individual's current
/// `SimIndividual::held_object()` — SPEC-discovery-and-chronicle.md
/// Success Criterion 2's tool-gated `Ingest`. A live hunted
/// `ResourceKind` (`ResourceKind::requires_tool_to_acquire() == true`,
/// i.e. `AnimalBiomass`/`Fish`) is only actually consumed from `food`
/// when `held_object` is `Some` and [`qualifies_for_hunting`] it;
/// otherwise this is a **hard failure**, not a penalty — the patch is
/// peeked (via `consume_at_with_kind`'s own non-mutating `amount ==
/// 0.0` idiom, already used elsewhere in this crate's tests) to learn
/// what kind is there without ever touching its quantity, and if the
/// precondition isn't met, `food.consume_at_with_kind` is simply never
/// called with a real amount — so zero food and zero energy fall out
/// naturally from "nothing was actually consumed," the same shape as
/// "no patch was here at all," rather than a dedicated new
/// `ActionError` variant. This deliberately does **not** go through
/// `motor::ActionError`/`evaluate_action_with`: `motor` explicitly
/// disclaims owning "is there something to [...] ingest" legality (see
/// that crate's `evaluate_action_with` doc comment) because it has no
/// access to ecology/inventory state — the tool precondition is
/// exactly that kind of deeper, world-state-dependent legality, so it
/// belongs here, next to the food-patch lookup it depends on, not in
/// `motor`.
///
/// `ResourceKind::Carrion` (`is_hunted() == true` but
/// `requires_tool_to_acquire() == false`) never hits the precondition
/// above — scavenging never requires a tool — but every hunted-tier
/// kind that *is* actually consumed (including `Carrion`) still pays
/// [`BASE_HUNTED_INGEST_EFFORT_COST`], scaled down continuously by
/// `held_object`'s sharpness via `materials::apply_effort_multiplier`
/// (`sharpness == 0.0`/no held object pays the full, undiscounted
/// cost) — see that constant's doc comment for why this, rather than
/// directly discounting `energy_restored_per_unit_food`, is the chosen
/// mechanism.
///
/// `nearby_fire_remaining_fuel` is the caller's real
/// `ecology::FireGrid::nearby_fire_remaining_fuel` reading at
/// `position` (`None` if no lit fire is close enough to cook/burn
/// anything here) — Task T3.2's cooking mechanism (see
/// [`COOKING_LOW_FUEL_THRESHOLD`]'s doc comment). `tick`/`individual_id`
/// are only used to seed that mechanism's deterministic
/// cook-or-burn roll ([`food_burns_near_fire`]) and have no other
/// effect on this function.
#[allow(clippy::too_many_arguments)]
pub fn apply_tick_biology(
    biology: &mut BiologicalState,
    lifespan_ticks: f32,
    action: ActionIntent,
    position: LocalPosition,
    food: &mut ForagingGrid,
    near_drinkable_water: bool,
    metabolic_config: &MetabolicConfig,
    held_object: Option<materials::MaterialProperties>,
    ambient_temperature: f32,
    thermal_buffer_coefficient: f32,
    nearby_fire_remaining_fuel: Option<f32>,
    tick: u64,
    individual_id: u64,
) -> IngestOutcome {
    if !biology.is_alive() {
        return IngestOutcome::default();
    }
    let _ = biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
    // Passive thirst rise — same flat-constant drift shape as the
    // hunger/energy drift immediately around it; see
    // `THIRST_PER_TICK`'s own doc comment for why its rate is
    // deliberately much gentler than hunger's.
    let _ = biology.adjust_thirst(THIRST_PER_TICK);
    // SPEC-energy-and-nutrition.md Task E2.1: a real Rest taken at
    // night actively restores energy toward energy_capacity — see
    // `night_rest_restoration_per_tick`'s own doc comment for the exact
    // formula. Every other action/time-of-day combination (including
    // Rest by day) pays the ordinary flat passive drain, unaffected by
    // this change.
    if is_night(tick) && matches!(action.kind, ActionKind::Rest) {
        let restoration =
            night_rest_restoration_per_tick(thermal_buffer_coefficient, tick, position, individual_id);
        let _ = biology.adjust_energy(restoration);
        // Pleasure trigger (judgment call — see `PLEASURE_PER_ENERGY_
        // RESTORED`'s doc comment): a real sheltered night's Rest
        // actually restoring energy is treated as "something good
        // happened to my body," symmetric to pain's real-injury
        // trigger below.
        let _ = biology.adjust_pleasure(restoration * PLEASURE_PER_ENERGY_RESTORED);
    } else {
        let _ = biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);
    }
    // Thermal drift (Task T1.3): body temperature moves toward the real
    // per-tile `ambient_temperature` this tick, at a rate `thermal_
    // buffer_coefficient` modulates — lower coefficient (more buffered
    // terrain, e.g. Forest) means a smaller step toward ambient than
    // higher coefficient (more exposed terrain, e.g. Ice) produces for
    // the same gap, same "drift/drain, then consequence-check" shape
    // the passive hunger/energy drift above and `apply_metabolic_
    // consequences` below already have.
    let thermal_step =
        (ambient_temperature - biology.temperature()) * THERMAL_DRIFT_BASE_RATE * thermal_buffer_coefficient;
    let _ = biology.adjust_temperature(thermal_step);
    let mut outcome = IngestOutcome::default();
    if matches!(action.kind, ActionKind::Ingest) {
        // Drinking: reuses the existing `Ingest` primitive rather than a
        // new `ActionKind` (same "reuse the existing primitive"
        // reasoning `qualifies_for_hunting`'s own doc comment gives for
        // tool-gating). Unlike food, there's no finite pool here to
        // deplete — `near_drinkable_water` is a plain terrain fact, not
        // a resource — so this always succeeds in full when true,
        // independent of whatever the food-patch lookup below finds at
        // this same tile (a coastal food patch lets one `Ingest`
        // legitimately do both).
        if near_drinkable_water {
            let _ = biology.adjust_thirst(-DRINK_THIRST_REDUCTION);
        }
        // Non-mutating peek: `consume(0.0)` never changes a pool's
        // quantity (see `ResourcePool::consume`), so this only learns
        // what kind (if any) is here without yet committing to consume
        // it — required so a disqualified attempt at a live hunted
        // kind leaves the patch completely untouched, not partially
        // consumed-then-undone.
        let (_, peeked_kind) = food.consume_at_with_kind(position.x, position.y, 0.0);
        let may_ingest = match peeked_kind {
            Some(kind) if kind.requires_tool_to_acquire() => held_object
                .map(|props| qualifies_for_hunting(&props))
                .unwrap_or(false),
            _ => true,
        };
        if may_ingest {
            let (amount, kind) =
                food.consume_at_with_kind(position.x, position.y, INGEST_ATTEMPT_AMOUNT);
            outcome.consumed = amount;
            if let Some(kind) = kind.filter(|_| outcome.consumed > 0.0) {
                outcome.kind = Some(kind);
                outcome.tool_assisted_hunt_succeeded = kind.requires_tool_to_acquire();
                outcome.scavenged_carrion = kind == ResourceKind::Carrion;
                outcome.drove_to_exactly_zero = outcome.consumed < INGEST_ATTEMPT_AMOUNT;
                let _ = biology.adjust_hunger(-outcome.consumed);
                let mut energy_delta = outcome.consumed * energy_restored_per_unit_food(kind);
                // Task T3.2: a real Ingest consumed close enough to a
                // real lit fire to be cooked (or burnt) over — see
                // COOKING_LOW_FUEL_THRESHOLD's doc comment for the full
                // mechanism. Applies to the gross restorative value,
                // before the separate hunted-tier effort cost below, so
                // it affects hunted and gathered kinds identically (the
                // effort cost is about butchering/preparing effort, not
                // about how the food was cooked).
                if let Some(remaining_fuel) = nearby_fire_remaining_fuel {
                    if food_burns_near_fire(remaining_fuel, tick, position, individual_id) {
                        outcome.burnt = true;
                        energy_delta *= COOKING_BURN_PENALTY_MULTIPLIER;
                    } else {
                        outcome.cooked = true;
                        energy_delta *= COOKING_BONUS_MULTIPLIER;
                    }
                }
                if kind.is_hunted() {
                    let sharpness = held_object.map(|props| props.sharpness).unwrap_or(0.0);
                    energy_delta -= materials::apply_effort_multiplier(
                        BASE_HUNTED_INGEST_EFFORT_COST,
                        sharpness,
                        &materials::ProcessingEffortConfig::default(),
                    );
                }
                let _ = biology.adjust_energy(energy_delta);
                // SPEC-energy-and-nutrition.md Task E1.3: a successful
                // Ingest also restores the food-governed
                // `energy_capacity` ceiling — capped at `1.0` by
                // `adjust_energy_capacity` itself — proportional to
                // food consumed. Deliberately reuses this exact
                // `energy_delta` (same cooking bonus/burn penalty and
                // hunted-tier effort cost already folded in above)
                // rather than a separately-calibrated value: "restores
                // alongside its existing hunger/energy effects," per
                // the spec, not a parallel economy with its own rate.
                // Clamped to non-negative: a successful Ingest must
                // never *reduce* the ceiling, even in the
                // (not-supposed-to-happen, per
                // BASE_HUNTED_INGEST_EFFORT_COST's own doc comment, but
                // not proven impossible for every held-object
                // sharpness/cooking-penalty combination) edge case
                // where effort cost and a burn penalty combine to drive
                // this negative.
                let capacity_gain = energy_delta.max(0.0);
                let capacity_before = biology.energy_capacity();
                let _ = biology.adjust_energy_capacity(capacity_gain);
                // Pleasure trigger (judgment call — see
                // `PLEASURE_PER_CAPACITY_RESTORED`'s doc comment): a
                // real Ingest actually restoring the energy_capacity
                // ceiling is this project's chosen "something good
                // happened to my body" signal, symmetric to pain's
                // real-injury trigger in `social::inflict_injury`.
                let _ = biology.adjust_pleasure(capacity_gain * PLEASURE_PER_CAPACITY_RESTORED);
                // SPEC-energy-and-nutrition.md Task E4.1: "immediate
                // need," defined concretely, is restoring this
                // individual's own `energy_capacity` back up to its
                // `1.0` ceiling. Whatever this Ingest's gross capacity
                // restoration would have overflowed past that ceiling —
                // real nutritional value this individual's own body
                // genuinely could not use, since `adjust_energy_capacity`
                // clamps it away — is the one concrete, documented
                // definition of surplus this task uses: `max(0,
                // (capacity_before + capacity_gain) - 1.0)`. This is
                // deliberately *not* "anything beyond relieving current
                // hunger": that alternative (surplus = consumed minus
                // hunger-before-this-tick) would make a founder's very
                // first bite — eaten while hunger is still near `0.0`,
                // long before it has rebuilt any real deficit — count as
                // ~100% surplus, instantly handing away food a brand new
                // individual hasn't even had a chance to need yet. Under
                // this rule, a founder at full capacity (the common early
                // case) still deposits something (their meal was
                // genuinely wasted on their own ceiling), but the
                // *magnitude* is bounded by one Ingest's small capacity-
                // restoration value (a few hundredths, per
                // `BASE_HUNTED_INGEST_EFFORT_COST`'s own doc comment on
                // typical per-Ingest energy payoffs) rather than the
                // gross consumed-food quantity — never the dramatic
                // "hoard the whole first bite" outcome the task's
                // acceptance criteria warn against. An individual whose
                // capacity was already below `1.0` before this Ingest,
                // and whose restoration doesn't push them past it,
                // deposits exactly `0.0` — a real, reachable, documented
                // zero case.
                let surplus = (capacity_before + capacity_gain - 1.0).max(0.0);
                let _ = biology.adjust_carried_resources(surplus);
            }
        }
    }
    apply_metabolic_consequences(biology, metabolic_config);
    // T1.1's placeholder config — real calibration is explicitly out of
    // this task's scope (see `ThermalConfig::default`'s doc comment).
    apply_thermal_consequences(biology, &ThermalConfig::default());
    // Same "config built fresh each call, not threaded through as a
    // parameter" treatment `ThermalConfig::default()` just got above —
    // see `ThirstConfig::default`'s own doc comment for the reasoning.
    // The returned bool is the real, direct signal
    // `chronicle::infer_death_cause` needs to tag `DeathCause::
    // Dehydration` without inferring it after the fact — see
    // `apply_thirst_consequences`'s own doc comment.
    outcome.dehydration_fatal = apply_thirst_consequences(biology, &ThirstConfig::default());
    // Passive pain/pleasure decay — `BiologicalState`'s own doc
    // comments on both fields are explicit that neither decays on its
    // own; this is the one real tick-loop caller that does it. A
    // dead individual's `adjust_pain`/`adjust_pleasure` calls are
    // rejected by `BiologicalState`'s own dead-individual guard, same
    // no-op-on-a-corpse behavior every other call in this function
    // already has.
    let _ = biology.adjust_pain(-PAIN_DECAY_PER_TICK);
    let _ = biology.adjust_pleasure(-PLEASURE_DECAY_PER_TICK);
    if biology.is_alive() {
        let _ = biology.advance_age(1.0, lifespan_ticks);
    }
    outcome
}

/// Applies `Grasp`/`Release`/`Manipulate`'s real environmental
/// consequence against the individual's actual region state — the
/// wiring [`SimIndividual::apply_grasp_release`]/[`apply_manipulate`]
/// 's doc comments say was the missing half (SPEC-discovery-and-
/// chronicle.md Task D1.1's "raw materials" placement, now real via
/// `RegionRuntime::raw_materials`). Any other action is left untouched
/// (`_ => {}`), same dispatch shape `apply_tick_biology` already uses
/// for `Ingest`.
///
/// **`Manipulate`'s `adjacent` source** (the task's one open design
/// question): `RawMaterialGrid::generate` places at most one object per
/// tile, and an individual can only `Manipulate` while standing on a
/// tile — so "an object was adjacent and reachable" and "an object is
/// at the individual's own tile" collapse to the same real lookup
/// `Grasp` already uses (`raw_materials.take_at(individual's position)`
/// ). This is the simpler, honest answer the task asks for: no second
/// adjacency/radius concept is invented just to give `Manipulate` a
/// different-looking source than `Grasp` has, since this codebase has
/// no tile-radius-based adjacency model for anything yet.
///
/// **Lost-and-found discipline:** `Grasp`/`Manipulate` both briefly
/// remove a candidate object from the grid via `take_at` before
/// re-deriving the action's real legality/effect through
/// [`SimIndividual::apply_grasp_release`]/[`apply_manipulate`]. If the
/// gated method reports the action didn't actually consume it (e.g.
/// `Grasp`'s evaluation failed, or `Manipulate` found nothing held to
/// combine with), the object is written straight back via `place_at`
/// rather than silently vanishing from the world. `Release` writes the
/// previously-held object back into the environment at the
/// individual's current position when the release is legal — "released
/// objects shouldn't just vanish" (Task's explicit requirement) — there
/// is nowhere else physically sensible for it to go than the tile the
/// individual is standing on when it lets go. `Manipulate`'s `separate`
/// consequence ([`ManipulateOutcome::Separated`]) reuses this exact
/// same placement: the half the individual doesn't keep is written
/// back via `place_at` at the individual's current position, same as
/// `Release`'s dropped object and a failed `Grasp`/`Manipulate`
/// attempt's returned one — there is no second, different-looking
/// placement convention for "the half that didn't stay in hand."
///
/// Returns `(crafted_object, fire_ignited)`: whether `Manipulate`
/// actually combined a held object with an adjacent one this tick
/// (`ManipulateOutcome::Combined`) — the real trigger for
/// `chronicle::Event::CraftedObject`, per
/// `SPEC-discovery-and-chronicle.md`'s gap-closing task — and whether
/// it separately ignited a real `ecology::FireGrid` entry (Task T2.3 —
/// see [`try_ignite_fire`]). Both are `(false, false)` for every other
/// action/outcome, including a legal but no-op `Manipulate`, a
/// `Manipulate` that only separated (`crafted_object` stays `false` —
/// a split is not a craft), and `Grasp`/`Release`, which have no
/// "crafted"/"ignited" consequence of their own. The two returned
/// flags are independent: a single `Manipulate` can combine materials,
/// ignite a fire, both, or neither, depending on what's actually
/// held/adjacent/underfoot that tick — `separate` never sets
/// `crafted_object`, since combine and separate are mutually exclusive
/// per `apply_manipulate`'s precondition.
fn apply_tick_discovery(
    individual: &mut SimIndividual,
    regions: &mut HashMap<RegionId, RegionRuntime>,
    action: ActionIntent,
) -> (bool, bool) {
    match action.kind {
        ActionKind::Grasp => {
            let region = region_runtime_mut(regions, individual.region);
            let available = region
                .raw_materials
                .take_at(individual.position.x, individual.position.y);
            let grasped = individual.apply_grasp_release(
                action,
                &region.map,
                &MotorConfig::default(),
                available,
            );
            if grasped.is_err() {
                if let Some(props) = available {
                    region
                        .raw_materials
                        .place_at(individual.position.x, individual.position.y, props);
                }
            }
            (false, false)
        }
        ActionKind::Release => {
            let previously_held = individual.held_object();
            let region = region_runtime_mut(regions, individual.region);
            let released =
                individual.apply_grasp_release(action, &region.map, &MotorConfig::default(), None);
            if released.is_ok() {
                if let Some(props) = previously_held {
                    region
                        .raw_materials
                        .place_at(individual.position.x, individual.position.y, props);
                }
            }
            (false, false)
        }
        ActionKind::Manipulate => {
            let region = region_runtime_mut(regions, individual.region);
            let adjacent = region
                .raw_materials
                .take_at(individual.position.x, individual.position.y);
            let outcome =
                individual.apply_manipulate(action, &region.map, &MotorConfig::default(), adjacent);
            let combined = matches!(outcome, Ok(ManipulateOutcome::Combined(_)));
            if !combined {
                if let Some(props) = adjacent {
                    region
                        .raw_materials
                        .place_at(individual.position.x, individual.position.y, props);
                }
            }
            if let Ok(ManipulateOutcome::Separated { released, .. }) = outcome {
                region
                    .raw_materials
                    .place_at(individual.position.x, individual.position.y, released);
            }
            let fire_ignited = try_ignite_fire(individual, region);
            // Task's real durability wear site (b): a real ignition
            // just consumed a held fire-starting tool's structural
            // integrity exactly as hunting does below — see
            // `TOOL_WEAR_PER_USE`'s doc comment.
            if fire_ignited {
                individual.wear_held_object(TOOL_WEAR_PER_USE);
            }
            (combined, fire_ignited)
        }
        _ => (false, false),
    }
}

/// SPEC-thermal-and-shelter.md Task T2.3's real `Manipulate` consequence
/// for fire — see [`qualifies_for_fire_starting`]'s doc comment for the
/// full ignition-trigger design decision. A legal `Manipulate` whose
/// individual currently holds a real object [`qualifies_for_fire_starting`]
/// AND is standing on a real, consumable `ecology::ResourceKind::Wood`
/// patch ignites a new `ecology::FireGrid` entry at the individual's
/// position, consuming up to [`WOOD_FUEL_PER_IGNITION`] real Wood as the
/// fire's starting fuel.
///
/// Checks for an already-lit fire at this exact tile *before* touching
/// the Wood patch (`FireGrid::remaining_fuel_at`, non-mutating) rather
/// than consuming Wood first and discovering `FireGrid::ignite_at`
/// refused it — `ForagingGrid` has no "give a consumed quantity back"
/// API the way `RawMaterialGrid::place_at` does for a discrete object
/// (a `ResourcePool`'s quantity isn't a discrete, returnable thing), so
/// avoiding the wasted consumption in the first place is the only
/// honest option here, not an optimization.
///
/// No real Wood at this tile (peeked non-mutating via
/// `consume_at_with_kind(.., 0.0)`, the same idiom `apply_tick_biology`'s
/// `Ingest` peek already uses — including the case where a patch exists
/// but has already been foraged down to exactly `0.0`, which still
/// reports `Some(Wood)` from the peek but consumes nothing real when
/// actually attempted) is a legal no-op, same shape every other
/// under-qualified/nothing-there action in this crate already has.
fn try_ignite_fire(individual: &SimIndividual, region: &mut RegionRuntime) -> bool {
    let Some(held) = individual.held_object() else {
        return false;
    };
    if !qualifies_for_fire_starting(&held) {
        return false;
    }
    let (x, y) = (individual.position.x, individual.position.y);
    if region.fire.remaining_fuel_at(x, y).is_some() {
        return false;
    }
    let (_, peeked_kind) = region.food.consume_at_with_kind(x, y, 0.0);
    if peeked_kind != Some(ResourceKind::Wood) {
        return false;
    }
    let fuel = region.food.consume_at(x, y, WOOD_FUEL_PER_IGNITION);
    if fuel <= 0.0 {
        return false;
    }
    region.fire.ignite_at(x, y, fuel)
}

/// The exact tile [`Direction::delta`] points to from `position`, or
/// `None` if that tile would fall outside the region's bounds. Used by
/// [`apply_tick_social_interactions`] to find `Strike`'s real target
/// tile.
///
/// Deliberately duplicates `motor::evaluate_action_with`'s own `Move`
/// bounds check rather than reusing it: that function also checks
/// terrain passability (`MotorConfig::impassable_terrain`), which is
/// the wrong question here — whether a *tile* is impassable terrain has
/// nothing to do with whether a *living individual* could physically be
/// standing on it (an individual's own current position is never
/// re-validated against passability either, once it's there), so this
/// stays a narrower, honest "is this tile on the map at all" check.
fn adjacent_tile(position: LocalPosition, direction: Direction) -> Option<LocalPosition> {
    let (dx, dy) = direction.delta();
    let new_x = position.x as i64 + dx;
    let new_y = position.y as i64 + dy;
    if new_x < 0 || new_y < 0 || new_x >= REGION_SIZE as i64 || new_y >= REGION_SIZE as i64 {
        return None;
    }
    Some(LocalPosition {
        x: new_x as u32,
        y: new_y as u32,
    })
}

/// Whether `a`/`b` are "adjacent" for `PhysicalInteraction`'s
/// proximity-contact precondition — same tile, or any of the 8
/// surrounding tiles (Chebyshev distance `<= 1`). Deliberately broader
/// and direction-agnostic, unlike `Strike`'s adjacency (the exact tile
/// [`adjacent_tile`] computes from a `Direction`):
/// `motor::ActionKind::PhysicalInteraction` carries no direction at all
/// (its own doc comment: "only asserts 'I am in contact'"), and this
/// codebase has no existing tile-radius adjacency model to reuse
/// (`SimIndividual::apply_manipulate`'s own doc comment makes the same
/// observation). Same-tile (distance `0`) counts as adjacent too —
/// `motor` has no collision prevention (see
/// `motor::evaluate_action_with`), so two individuals ending up
/// co-located is a real, common case, not a degenerate one to exclude.
fn are_adjacent(a: LocalPosition, b: LocalPosition) -> bool {
    let dx = (a.x as i64 - b.x as i64).abs();
    let dy = (a.y as i64 - b.y as i64).abs();
    dx <= 1 && dy <= 1
}

/// Whether a real water-passable tile (`TerrainType::ShallowWater` or
/// `TerrainType::Coast`) is at `position` or any of its 8 neighbours —
/// `apply_tick_biology`'s real "on or adjacent to drinkable water" rule
/// for treating an `Ingest` attempt as a drink. Reuses the exact
/// inclusive 3x3 neighbourhood [`are_adjacent`] already defines for a
/// different purpose (contact adjacency) rather than inventing a second
/// adjacency shape.
///
/// `TerrainType::DeepOcean` deliberately does **not** count, even
/// though it is physically "water" — it's impassable
/// (`TerrainType::is_passable`), so no individual can ever actually
/// stand on or next to a reachable edge of it under this project's
/// existing impassable-terrain convention (an individual bordering deep
/// ocean is, by construction, standing on the shallow/coastal tile
/// between them, which already counts). `TerrainType::Wetland` also
/// does not count: it's "standing moisture" per its own doc comment on
/// `thermal_buffer_coefficient`, not open water a thirsty individual
/// could actually drink from — a judgment call, not a load-bearing one
/// either way.
fn water_passable_tile_nearby(map: &RegionMap, position: LocalPosition) -> bool {
    for dy in -1i64..=1 {
        for dx in -1i64..=1 {
            let x = position.x as i64 + dx;
            let y = position.y as i64 + dy;
            if x < 0 || y < 0 || x >= REGION_SIZE as i64 || y >= REGION_SIZE as i64 {
                continue;
            }
            let terrain = map.tile_at(x as u32, y as u32).terrain;
            if matches!(terrain, TerrainType::ShallowWater | TerrainType::Coast) {
                return true;
            }
        }
    }
    false
}

/// Safe, disjoint mutable borrows of `slice[i]` and `slice[j]`
/// (`i != j`) — the standard split-at-mut idiom, needed because
/// `Strike`/`PhysicalInteraction`'s real consequence mutates two
/// different individuals in the same `Vec` at once (biology on one or
/// both sides, `interaction_history` on both), which a single `&mut
/// individuals[i]` can't express. Every call site below only ever
/// passes a `j` already known to differ from `i` by construction.
fn two_mut<T>(slice: &mut [T], i: usize, j: usize) -> (&mut T, &mut T) {
    assert_ne!(i, j, "two_mut requires two distinct indices");
    if i < j {
        let (left, right) = slice.split_at_mut(j);
        (&mut left[i], &mut right[0])
    } else {
        let (left, right) = slice.split_at_mut(i);
        (&mut right[0], &mut left[j])
    }
}

/// Resolves this tick's real `Strike`/`PhysicalInteraction` world-side
/// consequences across every individual in `individuals` — the real
/// gap this task closes: `social::inflict_injury`/`social::
/// transfer_resources` were real and tested (`crates/social`), and both
/// actions were already selectable by a live brain
/// (`brain_api::ALL_ACTIONS`), but nothing in any live tick loop ever
/// called either function, so choosing `Strike`/`PhysicalInteraction`
/// was legal but had zero world-side effect.
///
/// **Why this is a separate pass, not part of
/// [`advance_individual_one_tick`]:** that function's own doc comment
/// is explicit that it only ever has one individual's state plus
/// shared terrain/foraging/raw-material state in scope — it
/// structurally cannot see *another* individual, which both `Strike`
/// and `PhysicalInteraction` require. This function must therefore run
/// as its own pass over the whole population, **after** every
/// individual's own `advance_individual_one_tick` call for `tick` has
/// already completed (it reads each individual's final, post-movement
/// `position` and the action it chose this tick via
/// `SimIndividual::last_action`, which `advance_individual_one_tick`
/// sets before it moves/applies consequences).
///
/// Both liveness checks (striker/target, or both `PhysicalInteraction`
/// participants) are read *after* this tick's own biological
/// consequences already ran — a documented simplification: an
/// individual whose action this tick was `Strike`/`PhysicalInteraction`
/// but who then died this same tick from an unrelated cause (starvation,
/// old age) is treated as never having acted, rather than resolving a
/// simultaneity question (did the strike land before or after the fatal
/// hunger tick?) this codebase has no ordering model to answer honestly.
///
/// **`Strike` → injury:** a living striker whose `last_action` was
/// `Strike(direction)`, with a living target standing on the exact
/// adjacent tile `direction` points to ([`adjacent_tile`]; off the edge
/// of the map is simply "no target," not a panic), inflicts
/// [`strike_injury_amount`] real health damage via `social::
/// inflict_injury`, scaled by [`strike_damage_multiplier`] against
/// whatever the striker currently holds — an unarmed strike (or one
/// with an object below [`MINIMUM_STRIKE_WEAPON_DENSITY`]) is unchanged
/// from before that mechanic existed. No target on that tile is a legal
/// no-op, same shape `Grasp` already has for "nothing there to grasp." If more than one
/// living individual occupies that exact tile (motor has no collision
/// prevention), the lowest-indexed one in `individuals` is the target,
/// deterministically — an arbitrary but consistent tie-break, not an
/// unspecified "first found."
///
/// **Mutual `PhysicalInteraction` → resource transfer:** a pair of
/// living individuals, both [`are_adjacent`] and both choosing
/// `PhysicalInteraction` this tick, triggers exactly one `social::
/// transfer_resources` call between them (giver/amount rule: see
/// [`PHYSICAL_INTERACTION_TRANSFER_FRACTION`]'s doc comment). Each pair
/// is resolved at most once per tick (`i < j` iteration, not twice from
/// each side).
///
/// Every real injury or transfer records a real `social::
/// InteractionRecord` into **both** participants'
/// `SimIndividual::interaction_history` — Success Criterion 4's "produce
/// measurable social interaction history," now actually fed real data
/// instead of existing with zero live callers.
pub fn apply_tick_social_interactions(individuals: &mut [SimIndividual], tick: u64) {
    let len = individuals.len();

    // --- Strike -> injury ---
    for i in 0..len {
        if !individuals[i].biology.is_alive() {
            continue;
        }
        let Some(ActionKind::Strike(direction)) = individuals[i].last_action else {
            continue;
        };
        let region_i = individuals[i].region;
        let position_i = individuals[i].position;
        let Some(target_position) = adjacent_tile(position_i, direction) else {
            continue;
        };
        let Some(j) = (0..len).find(|&j| {
            j != i
                && individuals[j].region == region_i
                && individuals[j].position == target_position
                && individuals[j].biology.is_alive()
        }) else {
            continue;
        };
        let held_object = individuals[i].held_object();
        let amount = strike_injury_amount(individuals[i].traits.strength)
            * strike_damage_multiplier(held_object.as_ref());
        let (striker, target) = two_mut(individuals, i, j);
        if social::inflict_injury(&mut target.biology, amount).is_ok() {
            let striker_id = striker.id;
            let target_id = target.id;
            striker
                .interaction_history
                .record(target_id, InteractionKind::Injury { amount }, tick);
            target
                .interaction_history
                .record(striker_id, InteractionKind::Injury { amount }, tick);
        }
    }

    // --- Mutual PhysicalInteraction -> resource transfer ---
    for i in 0..len {
        if !individuals[i].biology.is_alive()
            || !matches!(individuals[i].last_action, Some(ActionKind::PhysicalInteraction))
        {
            continue;
        }
        for j in (i + 1)..len {
            if !individuals[j].biology.is_alive()
                || !matches!(individuals[j].last_action, Some(ActionKind::PhysicalInteraction))
            {
                continue;
            }
            if individuals[i].region != individuals[j].region
                || !are_adjacent(individuals[i].position, individuals[j].position)
            {
                continue;
            }
            let (a, b) = two_mut(individuals, i, j);
            let (giver, receiver) = match a
                .biology
                .carried_resources()
                .partial_cmp(&b.biology.carried_resources())
            {
                Some(std::cmp::Ordering::Greater) => (a, b),
                Some(std::cmp::Ordering::Less) => (b, a),
                // Tied (including "neither is carrying anything"):
                // nothing to give, a legal no-op — see
                // `PHYSICAL_INTERACTION_TRANSFER_FRACTION`'s doc
                // comment.
                _ => continue,
            };
            let amount = giver.biology.carried_resources() * PHYSICAL_INTERACTION_TRANSFER_FRACTION;
            if let Ok(actual) =
                social::transfer_resources(&mut giver.biology, &mut receiver.biology, amount)
            {
                if actual > 0.0 {
                    let giver_id = giver.id;
                    let receiver_id = receiver.id;
                    giver.interaction_history.record(
                        receiver_id,
                        InteractionKind::ResourceTransfer { amount: actual },
                        tick,
                    );
                    receiver.interaction_history.record(
                        giver_id,
                        InteractionKind::ResourceTransfer { amount: actual },
                        tick,
                    );
                    // SPEC-energy-and-nutrition.md Task E4.2: the real
                    // consequence that makes sharing actually prevent
                    // starvation. `giver`'s surplus was deposited in
                    // exactly the same units `energy_capacity`-overflow
                    // uses (see `apply_tick_biology`'s Task E4.1 comment
                    // — this is the same quantity, just carried instead
                    // of wasted), so converting it 1:1 on receipt needs
                    // no new unit/rate of its own.
                    //
                    // **Trigger: automatic on receipt, not a separate
                    // receiver action.** This codebase has no
                    // `ActionKind` for "consume my stockpile," and
                    // E5.1's own architectural guardrail is explicit
                    // that this task must not add one — every other
                    // biological consequence in this crate (Ingest's
                    // hunger/energy/capacity effects, a Strike's
                    // injury) is likewise an automatic, un-gated
                    // consequence of the action that caused it, not a
                    // second action the receiver must separately
                    // choose to "activate." A real `PhysicalInteraction`
                    // is already the deliberate, mutually-chosen act;
                    // requiring a second one to actually benefit from
                    // what was just received would make receiving food
                    // from a neighbor strictly worse than eating it
                    // yourself, undermining the entire point of this
                    // spec's cooperative-sharing half.
                    //
                    // Only the portion the receiver's own ceiling can
                    // actually absorb is converted/consumed —
                    // `adjust_energy_capacity` would silently clamp any
                    // excess away regardless, but computing the real
                    // absorbed amount here means an already-well-fed
                    // receiver's unneeded remainder stays as their own
                    // real `carried_resources` (available to give away
                    // again) rather than being wastefully destroyed.
                    // This mirrors Task E4.1's own overflow handling on
                    // the giving side exactly: nothing is ever
                    // conjured or discarded, only moved.
                    let capacity_before = receiver.biology.energy_capacity();
                    let absorbed = actual.min((1.0 - capacity_before).max(0.0));
                    let _ = receiver.biology.adjust_energy_capacity(absorbed);
                    let _ = receiver.biology.adjust_carried_resources(-absorbed);
                }
            }
        }
    }
}

/// Real per-tick predator movement + attack resolution — Task N2.1
/// (`SPEC-nature-predators-and-nightfall.md`). Mirrors
/// [`apply_tick_social_interactions`]'s own "population-wide pass, run
/// once after every individual's own `advance_individual_one_tick`
/// call for `tick` has already completed" shape: predators need every
/// living individual's final `tick` position across a whole region,
/// which `advance_individual_one_tick` structurally cannot see on its
/// own (per that function's own doc comment — it only ever has one
/// individual plus shared terrain/foraging/raw-material state in
/// scope).
///
/// For every region with a live `RegionRuntime`, first advances that
/// region's `ecology::PredatorGrid` (`PredatorGrid::advance_all`)
/// against its own living individuals' real, current positions, gated
/// on the exact same [`is_night`] query N1.1 defines — no new day/night
/// model, no predator-specific clock. `rng_seed_component` mixes
/// [`PREDATOR_RNG_SALT`] and the region's own id into `tick`, so two
/// regions ticking at the same real `tick` never see identical spawn/
/// movement rolls, and a `PredatorGrid`'s own spawn/movement rolls
/// never silently correlate with any other hand-rolled RNG stream in
/// this codebase. Then, for every living individual now exactly
/// co-located with a live predator (`PredatorGrid::predator_at`),
/// inflicts real damage via `social::inflict_injury` — never a new
/// damage path — with [`predator_attack_damage`] computing the real
/// amount from that individual's own current tile's
/// `thermal_buffer_coefficient` (Task N2.2).
///
/// Returns the real `IndividualId`s who took a real predator hit this
/// exact tick — Task N2.3's direct, non-inferred fact
/// `chronicle::IndividualSnapshot::recently_attacked_by_predator` needs,
/// mirroring how `recently_injured` already derives from a real
/// `social::InteractionKind::Injury` `interaction_history` record (see
/// that field's own doc comment in `applications/region-node`) —
/// except a predator is not an `IndividualId`-bearing `SimIndividual`
/// at all (see `ecology::predators`'s own module doc on predators
/// staying outside `Brain`/`ActionKind` machinery entirely), so there
/// is no second participant to record a mutual `interaction_history`
/// entry against; this plain `Vec<IndividualId>` is the honest minimal
/// fact a caller needs instead.
pub fn apply_tick_predators(
    individuals: &mut [SimIndividual],
    regions: &mut HashMap<RegionId, RegionRuntime>,
    tick: u64,
) -> Vec<IndividualId> {
    let night = is_night(tick);

    let mut living_positions_by_region: HashMap<RegionId, Vec<LocalPosition>> = HashMap::new();
    for individual in individuals.iter() {
        if individual.biology.is_alive() {
            living_positions_by_region
                .entry(individual.region)
                .or_default()
                .push(individual.position);
        }
    }

    for (region_id, region) in regions.iter_mut() {
        let positions = living_positions_by_region
            .get(region_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let rng_seed_component = tick ^ PREDATOR_RNG_SALT ^ region_id.value();
        region
            .predators
            .advance_all(night, positions, rng_seed_component);
    }

    let mut attacked = Vec::new();
    for individual in individuals.iter_mut() {
        if !individual.biology.is_alive() {
            continue;
        }
        let Some(region) = regions.get(&individual.region) else {
            continue;
        };
        if !region
            .predators
            .predator_at(individual.position.x, individual.position.y)
        {
            continue;
        }
        let thermal_buffer_coefficient = region
            .map
            .tile_at(individual.position.x, individual.position.y)
            .terrain
            .thermal_buffer_coefficient();
        let amount = predator_attack_damage(thermal_buffer_coefficient);
        if social::inflict_injury(&mut individual.biology, amount).is_ok() {
            attacked.push(individual.id);
        }
    }
    attacked
}

/// Resolves this tick's real `Vocalise` production and perception
/// across the whole population — the same kind of gap
/// [`apply_tick_social_interactions`] closed for `Strike`/
/// `PhysicalInteraction`, now closed for communication:
/// `communication::{VocalSignal, perceive, observe_signal_outcome}` and
/// `memory::AssociativeMemory` were real and tested, and
/// `motor::ActionKind::Vocalise` was already selectable by a live brain
/// (`brain_api::ALL_ACTIONS`), but nothing in any live tick loop ever
/// produced a real signal or let anyone perceive one.
///
/// **Why this is a separate pass, not part of
/// [`advance_individual_one_tick`]:** identical structural reason
/// [`apply_tick_social_interactions`] already documents — perceiving
/// another individual's vocalisation requires seeing that OTHER
/// individual's position, which `advance_individual_one_tick`
/// structurally cannot do. Must run after every individual's own tick
/// for `tick` has completed (reads each individual's final, post-
/// movement `position`, this tick's real `last_action`
/// (`ActionKind::Vocalise` only produces a signal; every other action
/// produces none) and `last_reward` — see those fields' own doc
/// comments).
///
/// **Design decision — what counts as a learned "outcome":** a listener
/// associates a perceived signal with **its own** real biological
/// reward this tick (`SimIndividual::last_reward`, this individual's own
/// `biology::calculate_reward` result), never the speaker's.
/// `communication::observe_signal_outcome`'s own doc comment explicitly
/// leaves "what counts as an outcome" caller-supplied ("this crate has
/// no opinion..."), and `applications/experiment-runner`'s own
/// `communication_experiment.rs` — the one existing real, already-proven
/// integration of this exact mechanism in a live tick loop — already
/// made the identical choice: whatever reward the *listener* actually
/// experienced that tick is what gets recorded against whatever it
/// perceived that tick. This is classical conditioning ("I heard sound
/// X, then something good/bad happened TO ME"), not observational/
/// social learning ("I heard sound X, then something happened to
/// someone else nearby") — the latter would need a concept this
/// codebase has no other precedent for (attributing one individual's
/// outcome to a different individual's memory), and is a real, named,
/// un-built follow-up, not something this pass silently approximates.
///
/// A listener who perceives signals from more than one speaker this
/// tick (motor has no collision/audibility limit, so this is a real,
/// reachable case) records one separate `observe_signal_outcome` call
/// per perceived signal, processed in ascending speaker-index order —
/// deterministic, same tie-break discipline
/// [`apply_tick_social_interactions`] already uses. A listener never
/// perceives its own vocalisation (`i != j`), and a dead speaker/listener
/// never produces or perceives anything (both liveness checks happen
/// after this tick's own biological consequences already ran, same
/// documented simplification `apply_tick_social_interactions` already
/// accepts for `Strike`/`PhysicalInteraction`).
pub fn apply_tick_communication(
    individuals: &mut [SimIndividual],
    repertoire: &communication::SignalRepertoire,
    propagation_config: &communication::PropagationConfig,
    tick: u64,
) {
    // Every real signal actually produced this tick, paired with its
    // speaker's index — collected first (before any listener processing)
    // so a listener's own position/liveness, read below, can never
    // influence which signals exist to be perceived.
    let mut signals: Vec<(usize, communication::VocalSignal)> = Vec::new();
    for (i, individual) in individuals.iter().enumerate() {
        if !individual.biology.is_alive() {
            continue;
        }
        let Some(ActionKind::Vocalise(repertoire_index)) = individual.last_action else {
            continue;
        };
        if let Some(signal) = communication::VocalSignal::vocalise(
            repertoire,
            communication::SignalId(repertoire_index),
            individual.region,
            individual.position,
            VOCALISE_SIGNAL_INTENSITY,
            VOCALISE_SIGNAL_DURATION_TICKS,
        ) {
            signals.push((i, signal));
        }
    }

    for (j, individual) in individuals.iter_mut().enumerate() {
        if !individual.biology.is_alive() {
            continue;
        }
        let listener_region = individual.region;
        let listener_position = individual.position;
        let outcome = individual.last_reward;
        for &(i, signal) in &signals {
            if i == j {
                continue; // never perceive one's own vocalisation
            }
            if let Some(perceived) = communication::perceive(
                &signal,
                listener_region,
                listener_position,
                propagation_config,
            ) {
                communication::observe_signal_outcome(
                    &mut individual.associative_memory,
                    &perceived,
                    outcome,
                    tick,
                );
            }
        }
    }
}

/// Resolves this tick's real, passive imitation-observation pass across
/// the whole population (SPEC-communication-social.md §27 /
/// `social::imitate`) — the gap this task closes: `social::imitate` was
/// real and tested in `crates/social` and could bias an observer's
/// `Brain` toward a demonstrated `(context, action, reward)`, but
/// nothing in any live tick loop ever called it, so a learned behavior
/// could never actually spread from one individual to a nearby one
/// purely by observation.
///
/// **Why this is a separate pass, not part of
/// [`advance_individual_one_tick`]:** the identical structural reason
/// [`apply_tick_social_interactions`]/[`apply_tick_communication`]
/// already document — observing another individual's action requires
/// seeing that OTHER individual's state, which `advance_individual_one_tick`
/// cannot do by construction. Must run after every individual's own
/// tick for `tick` has completed (reads each individual's final
/// position, `last_action`, and `last_reward`).
///
/// **Deliberately one-directional and passive, unlike mutual
/// `PhysicalInteraction`:** a demonstrator B needs no matching intent at
/// all — a living, adjacent B whose `last_action` this tick is `Some`
/// is sufficient, regardless of what the observer A itself chose to do.
/// A real-world observer doesn't need the other party's consent to
/// watch them; this pass doesn't invent a mutual-intent requirement the
/// real mechanism it models doesn't have.
///
/// **Adjacency:** [`are_adjacent`] — the same Chebyshev-distance-`<=1`,
/// co-location-included convention `apply_tick_social_interactions`'s
/// `PhysicalInteraction` half already uses, for the identical reason
/// (no finer-grained tile-radius adjacency model exists in this
/// codebase to reuse instead).
///
/// **Self-exclusion:** an individual never imitates itself — a
/// candidate demonstrator at the same population index as the observer
/// is always skipped.
///
/// **B's real reward is `last_reward`, never recomputed:** this is this
/// tick's real `biology::calculate_reward` result for B's own
/// `BiologicalDelta`, already computed once per individual, per tick,
/// inside [`advance_individual_one_tick`] (see that field's own doc
/// comment). Reusing it instead of recomputing a second time from
/// scratch is both less code and more honest — it's bit-for-bit the
/// exact reward B's own on-policy learning step already used this
/// tick, not a second, possibly-divergent calculation of "the same"
/// thing.
///
/// **A's context is `pending.observation`:** the real `Observation` A
/// itself sensed and decided from this very tick (`pending` is `Some`
/// only for an individual still alive after its own tick — see
/// [`Pending`]'s doc comment) — never a fabricated or freshly-resensed
/// one.
///
/// **Bounded to one demonstrator per observer per tick, gated by real
/// salience, AND rate-limited per observer — all three measured, not
/// guessed:** the first version of this pass imitated *every* eligible
/// adjacent demonstrator, every tick, mirroring
/// `apply_tick_social_interactions`'s own uncapped `PhysicalInteraction`
/// nested pass. That turned out to be a real, two-part behavioral
/// regression, not just a theoretical performance concern —
/// `region-node`'s own
/// `a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all`
/// test (a real, 2,500-tick, 5-seed, full-tick-loop measurement) went
/// from passing comfortably (`5/5`) to `2/5` seeds surviving once this
/// pass was wired in uncapped, and this project's founders all starting
/// fully co-located at `first_passable_tile` (see
/// [`BASE_STRIKE_INJURY_AMOUNT`]'s doc comment — the same real
/// clustering that constant's own calibration already had to account
/// for) is why: early on, nearly every individual is simultaneously
/// adjacent to nearly every other one.
///
/// Two independent, *measured* causes, each originally needing its own
/// fix — one of which has since been closed at the source (see the
/// "Update" paragraph below, after the original two-cause analysis):
///
/// 1. **Call-count flooding.** An uncapped pass calls `Brain::learn`
///    once *per adjacent demonstrator* for every observer, every tick —
///    for a 20-founder region that's up to `19` extra pseudo-experience
///    learning calls per individual per tick, dwarfing each
///    individual's own single real on-policy learning step. Capping to
///    the single most salient (largest `|reward|`) nearby demonstration
///    — ties broken deterministically by ascending demonstrator index,
///    the same lowest-index-wins convention
///    [`apply_tick_social_interactions`]'s own `Strike` target lookup
///    already uses — and additionally requiring that reward's magnitude
///    clear [`MINIMUM_SALIENT_IMITATION_REWARD`] (so an observer never
///    "imitates" a demonstrator whose only real outcome this tick was
///    ordinary passive metabolic drift, not anything earned by the
///    demonstrated action) addresses this *alone*: re-measured against
///    the same test, this got only as far as a bare, fragile `3/5`
///    (the test's own bare-minimum bar) no matter how high the salience
///    threshold was raised, short of a threshold so high imitation
///    almost never fires at all (which restores `5/5` but makes the
///    mechanism — and the leadership tally it feeds — nearly inert).
///    This cause is still real and still mitigated by the salience gate
///    today — see the "Update" paragraph below.
/// 2. **Eligibility-trace interruption.** `social::imitate` used to
///    always build a `terminal: true` pseudo-experience by design, and
///    `brain_tabular::TabularBrain::learn` wipes *every* live SARSA(λ)
///    eligibility trace on any terminal transition (its own
///    `clear_traces` doc comment: "an episode boundary severs credit
///    assignment"). `region-node`'s real founders use a nonzero
///    `lambda` (`TABULAR_LAMBDA = 0.8`), so every single real imitation
///    event — even a correctly-salience-gated one — was severing an
///    observer's own in-progress multi-step credit-assignment chain,
///    which is a much larger cost than the chain it was supposedly
///    teaching.
///
/// **Update — cause 2 fixed at the source, not just mitigated:**
/// `social::imitate`/`imitate_sequence` no longer build a `terminal:
/// true` pseudo-experience at all (see `imitate`'s own doc comment for
/// the full reasoning) — an observer imitating a one-off demonstrated
/// action was never actually at a real episode boundary, so claiming
/// one was both semantically wrong and the entire cause of the trace
/// wipe. `crates/social`'s own
/// `imitation_does_not_wipe_an_in_progress_eligibility_trace` test now
/// proves a real observer's own in-progress trace survives an interleaved imitation
/// event. [`IMITATION_COOLDOWN_TICKS`] was originally sized purely to
/// mitigate cause 2's trace-wiping side effect — with that side effect
/// gone, the cooldown was re-measured from scratch against the same
/// test (a real 2,500-tick, 5-seed sweep, with the fix applied) rather
/// than assumed obsolete: removing it entirely (cooldown `0`) still
/// regresses to `3/5` with the salience gate alone, confirming cause 1
/// (call-count flooding) is independent of cause 2 and still real on
/// its own. A much smaller cooldown than before — `15`, down from the
/// pre-fix `25` — restores the full `5/5` margin; see
/// [`IMITATION_COOLDOWN_TICKS`]'s own doc comment for the fine-grained
/// sweep (every integer cooldown from `0` to `20`, plus `25`) that
/// found it, including the non-monotonic, chaotic-looking region
/// between `9` and `20` the sweep exposed — a real property of this
/// feedback-driven population system, not a measurement error. The
/// salience gate, by contrast, still earns its keep for cause 1
/// independent of any cooldown value — removing it is a separate,
/// correctness-motivated choice (an observer should not be said to
/// "imitate" a demonstrator whose only real outcome was ordinary
/// passive metabolic drift), not something this re-measurement found a
/// survival-margin reason to touch, so it is kept unchanged at `0.01`.
///
/// Returns at most one real imitation event's demonstrator
/// `IndividualId` per observer, in ascending observer-index order. A
/// caller (`region-node`) feeds each of these into a real
/// `chronicle::LeadershipWindow` fact, per SPEC-discovery-and-
/// chronicle.md's Open Question on "simulated informal leadership." This
/// function itself has no chronicle dependency and no opinion about
/// what a caller does with the returned ids — the same "world-side
/// mechanism, caller-owned bookkeeping" split [`TickOutcome`]'s own doc
/// comment already draws.
pub const MINIMUM_SALIENT_IMITATION_REWARD: f32 = 0.01;

/// Minimum real ticks that must elapse between two
/// `social::imitate` calls in which the *same* individual was the
/// observer — see [`apply_tick_imitation`]'s own doc comment ("Two
/// independent, measured causes" / "Update") for the full, measured
/// reasoning and history.
///
/// **Original motivation (now closed at the source):** this constant
/// was first added purely to mitigate `social::imitate`'s now-removed
/// `terminal: true` pseudo-experience wiping a lambda>0
/// `brain_tabular::TabularBrain`'s (this project's real configured
/// founder brain — `applications/region-node`'s `TABULAR_LAMBDA =
/// 0.8`) SARSA(λ) eligibility traces on every single imitation event.
/// `social::imitate`/`imitate_sequence` no longer do that at all, so
/// this cooldown's *original* reason for existing is gone.
///
/// **Still needed, for a different, independent reason — re-measured,
/// not assumed obsolete:** removing this cooldown entirely (`0`) still
/// regresses `region-node`'s `a_majority_of_founders_survive_past_the_
/// tick_window_that_previously_killed_them_all` test (a real
/// 2,500-tick, 5-seed sweep) to `3/5` even with
/// [`MINIMUM_SALIENT_IMITATION_REWARD`]'s salience gate kept —
/// confirming [`apply_tick_imitation`]'s documented "call-count
/// flooding" cause is real and independent of the trace-wiping cause
/// this cooldown no longer needs to guard against. **Placeholder, not
/// finely calibrated** — same documented status every other constant
/// in this file carries, but genuinely re-measured: a full integer
/// sweep of every cooldown from `0` to `20` (plus the old `25`) against
/// the same test found the margin is a real, non-monotonic function of
/// the cooldown value in this feedback-driven population system — `0`
/// through `10` and `19`-`20` each reach only `3/5` or `4/5`, `12`-`14`
/// reach `4/5`, but `11` and the stable band `15`-`18` each reach the
/// full `5/5` margin this project's own established discipline prefers
/// over the bare minimum (see `BASE_STRIKE_INJURY_AMOUNT`'s doc comment
/// for the same "measure for margin, not the bare minimum" standard).
/// `15` is kept, both as the low end of that stable 4-value band
/// (lower-risk than the isolated single-value `11`) and a real,
/// measured reduction from the pre-fix `25` to less than half its
/// value, now that the cooldown is only covering the smaller of the two
/// original causes.
pub const IMITATION_COOLDOWN_TICKS: u64 = 15;

/// The reward [`apply_tick_imitation`] actually treats a demonstration
/// as carrying, once `social::election::ElectionState`'s formal leader
/// status is accounted for. `raw_reward * social::LEADER_IMITATION_
/// BONUS` when `is_leader`, `raw_reward` unchanged otherwise — a plain,
/// independently-testable function so the exact arithmetic
/// `apply_tick_imitation`'s salience comparison and `imitate()` call
/// both actually use can be proven without constructing a full tick/
/// patch scenario for every case (see this function's own tests for
/// the threshold-crossing case the bonus exists to produce).
fn leader_boosted_reward(raw_reward: f32, is_leader: bool) -> f32 {
    if is_leader {
        raw_reward * LEADER_IMITATION_BONUS
    } else {
        raw_reward
    }
}

pub fn apply_tick_imitation(
    individuals: &mut [SimIndividual],
    tick: u64,
    current_leader: Option<IndividualId>,
) -> Vec<IndividualId> {
    struct Demonstrator {
        index: usize,
        id: IndividualId,
        region: RegionId,
        position: LocalPosition,
        action: ActionKind,
        reward: f32,
    }

    // Every real demonstrator this tick, collected first (before any
    // observer processing) — same "collect, then apply" shape
    // `apply_tick_communication`'s own `signals` vector already uses,
    // for the identical reason: a later observer's own position/
    // liveness, read below, must never influence which demonstrations
    // exist to be observed.
    let demonstrators: Vec<Demonstrator> = individuals
        .iter()
        .enumerate()
        .filter_map(|(index, individual)| {
            if !individual.biology.is_alive() {
                return None;
            }
            let action = individual.last_action?;
            Some(Demonstrator {
                index,
                id: individual.id,
                region: individual.region,
                position: individual.position,
                action,
                reward: individual.last_reward,
            })
        })
        .collect();

    let mut imitated = Vec::new();
    let len = individuals.len();
    // `individuals[observer_index]` is read several times for different
    // purposes per iteration (liveness, cooldown, context, region,
    // position) and conditionally written once at the end
    // (`last_imitation_tick`) — not a plain single-container
    // `iter_mut().enumerate()` pattern, since the inner loop also scans
    // the separate, already-collected `demonstrators` slice.
    #[allow(clippy::needless_range_loop)]
    for observer_index in 0..len {
        if !individuals[observer_index].biology.is_alive() {
            continue;
        }
        let Some(context) = individuals[observer_index]
            .pending
            .as_ref()
            .map(|pending| pending.observation)
        else {
            continue;
        };
        // Cooldown gate — see [`IMITATION_COOLDOWN_TICKS`]'s doc comment
        // for the real, measured reason this exists: a `social::imitate`
        // call this recent means this observer's brain already took one
        // terminal-pseudo-episode trace wipe too recently to spend
        // another one yet.
        if let Some(last) = individuals[observer_index].last_imitation_tick {
            if tick.saturating_sub(last) < IMITATION_COOLDOWN_TICKS {
                continue;
            }
        }
        let observer_region = individuals[observer_index].region;
        let observer_position = individuals[observer_index].position;
        // Capped to the single most salient nearby demonstration this
        // tick, not every eligible one — see this function's own doc
        // comment ("Bounded to one demonstrator...") for the measured
        // reason this cap exists at all. "Most salient" is the largest-
        // magnitude real reward among eligible candidates (the most
        // dramatic real outcome is the most plausible thing to actually
        // draw an observer's attention); ties (including the common
        // all-zero-reward case) are broken deterministically by
        // ascending demonstrator index, the same lowest-index-wins
        // convention [`apply_tick_social_interactions`]'s own `Strike`
        // target lookup already uses.
        // A sitting elected leader's demonstrated actions carry extra
        // real weight here — see [`leader_boosted_reward`]'s own doc
        // comment for the formula and why this is the one place
        // `social::election`'s formal leader status feeds back into
        // gameplay (`chronicle::LeadershipWindow`'s informal tally
        // never does).
        let effective_reward =
            |d: &Demonstrator| -> f32 { leader_boosted_reward(d.reward, current_leader == Some(d.id)) };
        let mut most_salient: Option<&Demonstrator> = None;
        let mut most_salient_reward = 0.0_f32;
        for demonstrator in &demonstrators {
            if demonstrator.index == observer_index
                || demonstrator.region != observer_region
                || !are_adjacent(observer_position, demonstrator.position)
            {
                continue;
            }
            let candidate_reward = effective_reward(demonstrator);
            let is_more_salient = match most_salient {
                None => true,
                Some(_) => candidate_reward.abs() > most_salient_reward.abs(),
            };
            if is_more_salient {
                most_salient = Some(demonstrator);
                most_salient_reward = candidate_reward;
            }
        }
        if most_salient_reward.abs() >= MINIMUM_SALIENT_IMITATION_REWARD {
            let demonstrator = most_salient.expect("reward computed from a real most_salient");
            let observed_action = ActionIntent {
                kind: demonstrator.action,
            };
            imitate(
                &mut *individuals[observer_index].brain,
                context,
                observed_action,
                most_salient_reward,
            );
            individuals[observer_index].last_imitation_tick = Some(tick);
            imitated.push(demonstrator.id);
        }
    }
    imitated
}

/// What happened to one individual during one call to
/// [`advance_individual_one_tick`] — enough for a caller to update its
/// own bookkeeping (migration counters, death counters, etc.) without
/// this crate needing to own that bookkeeping itself.
///
/// The four fields beyond `alive`/`migrated` are
/// SPEC-discovery-and-chronicle.md's gap-closing task's addition: real,
/// per-tick facts a caller (`region-node`) needs to assemble a real
/// `chronicle::IndividualSnapshot`/`chronicle::HarvestVisit` each tick,
/// instead of chronicle's detection functions existing with no live
/// caller ever feeding them real data. Each is copied straight out of
/// this tick's real [`IngestOutcome`]/discovery dispatch — see those
/// for the exact derivation — not re-inferred from `alive`/`migrated`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TickOutcome {
    pub alive: bool,
    pub migrated: bool,
    /// This tick's `Ingest` succeeded on a live hunted `ResourceKind`
    /// while holding a qualifying tool — see
    /// [`IngestOutcome::tool_assisted_hunt_succeeded`].
    pub tool_assisted_hunt_succeeded: bool,
    /// This tick's `Ingest` succeeded on `ResourceKind::Carrion` — see
    /// [`IngestOutcome::scavenged_carrion`].
    pub scavenged_carrion: bool,
    /// This tick's `Manipulate` actually combined a held and adjacent
    /// object — see `apply_tick_discovery`'s doc comment.
    pub crafted_object: bool,
    /// This tick's `Manipulate` actually ignited a real
    /// `ecology::FireGrid` entry at this individual's position — see
    /// `apply_tick_discovery`'s `try_ignite_fire` (SPEC-thermal-and-
    /// shelter.md Task T2.3). Independent of `crafted_object`: a single
    /// `Manipulate` can set either, both, or neither.
    pub fire_ignited: bool,
    /// This tick's `Ingest` actually consumed something from a real
    /// foraging patch (any `ResourceKind`) — the real trigger for a
    /// caller to assemble a `chronicle::HarvestVisit` at the
    /// individual's current position. Deliberately a `bool`, not the
    /// raw `f32` amount: no consumer of this struct needs the exact
    /// amount, only whether a real harvest visit happened this tick
    /// (keeping `Eq` derivable, which an `f32` field would prevent).
    pub harvested: bool,
    /// Whether this tick's harvest (meaningful only if `harvested`)
    /// drove the patch to exactly `0.0` — see
    /// [`IngestOutcome::drove_to_exactly_zero`].
    pub drove_to_exactly_zero: bool,
    /// This tick's `Ingest` was cooked by a real nearby lit fire — see
    /// [`IngestOutcome::cooked`].
    pub cooked: bool,
    /// This tick's `Ingest` was burnt by a real nearby lit fire — see
    /// [`IngestOutcome::burnt`].
    pub burnt: bool,
    /// This tick's dehydration consequence step was what killed this
    /// individual — see [`IngestOutcome::dehydration_fatal`].
    pub dehydration_fatal: bool,
    /// This individual's brain was just run through
    /// `evolution::lifetime_conversion::convert_brain` and the result
    /// installed back into `individual.brain` — see
    /// [`LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION`]'s doc comment
    /// for the real trigger and its honestly-scoped live effect (a
    /// same-architecture snapshot/restore round trip, in this
    /// `TabularBrain`-only population — never an actual architecture
    /// change here).
    pub brain_converted: bool,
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
/// the region's edge — attempts a crossing into whatever lies across
/// the edge in `direction`: a land crossing (via
/// `attempt_boundary_crossing`, completely unchanged — Decision 4) if
/// `topology` has a land edge there, or a real maritime crossing (see
/// [`attempt_maritime_crossing`]) if it has a water edge there
/// instead. Any other reason the in-region move is illegal (not just
/// "out of bounds"), a true edge of the world in `direction` (neither
/// a land nor a water edge), a land or water neighbour the caller
/// doesn't hold a terrain entry for, or a land boundary crossing that
/// fails its own legality check all simply leave the individual where
/// it was — this mirrors the no-op fallback the inlined version had before
/// extraction. Returns whether a cross-region migration actually
/// happened (true for both a completed land crossing and a maritime
/// crossing the individual could afford; false if it couldn't, even
/// though that may still have killed the individual — see
/// [`attempt_maritime_crossing`]'s own doc comment).
fn resolve_movement(
    individual: &mut SimIndividual,
    direction: Direction,
    action: ActionIntent,
    regions: &HashMap<RegionId, RegionRuntime>,
    topology: &WorldTopology,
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
            if let Some(destination_region) = topology.neighbor(source_region, direction) {
                let Some(destination) = regions.get(&destination_region) else {
                    return false;
                };
                match attempt_boundary_crossing(
                    topology,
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
            } else if let Some((destination_region, route)) =
                topology.water_neighbor(source_region, direction)
            {
                // Same invariant land crossings already enforce (see
                // this function's own doc comment): a destination the
                // caller holds no terrain/foraging/fire state for can
                // never actually be migrated into, regardless of
                // whether the individual could afford the real energy
                // cost — the rest of this tick (`apply_tick_discovery`/
                // `apply_tick_biology`) unconditionally looks up
                // `individual.region` in `regions` afterward.
                if !regions.contains_key(&destination_region) {
                    return false;
                }
                attempt_maritime_crossing(individual, direction, destination_region, route)
            } else {
                false
            }
        }
        Err(_) => false,
    }
}

/// Where a maritime crossing lands, mirroring
/// `attempt_boundary_crossing`'s own edge-wrap rule exactly — but with
/// no destination-terrain legality check, since Decision 2 is explicit
/// that a water crossing is never illegal, only (potentially)
/// unaffordable; there is no `BoundaryConfig`-style impassable-terrain
/// concept for water edges to consult in the first place.
fn maritime_landing_position(position: LocalPosition, direction: Direction) -> LocalPosition {
    match direction {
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
    }
}

/// Resolves a real maritime crossing attempt (Decision 2/3): pays
/// [`maritime_crossing_cost`]'s real cost out of `individual`'s own
/// current `energy` if it can afford it, lands at
/// [`maritime_landing_position`], and wears a held qualifying boat down
/// by the same real [`TOOL_WEAR_PER_USE`] every other tool-qualified
/// action in this file already applies — the exact reuse
/// `TOOL_WEAR_PER_USE`'s own doc comment names as this spec's
/// not-yet-built hook.
///
/// An individual that cannot afford the real cost pays with its life
/// instead (Decision 2's chosen consequence): `energy_capacity`
/// collapses straight to `0.0`, the same existing starvation-is-fatal
/// pathway `BiologicalState::adjust_energy_capacity` already enforces
/// for sustained hunger — a real, attributable "drowning," not a
/// silent block. This is deliberately not a partial/graded injury: an
/// individual that attempts a crossing it fundamentally cannot afford
/// (Success Criterion 3's long crossing, for any swimmer, by
/// construction of [`WATER_CROSSING_ENERGY_COST_PER_DISTANCE_UNIT`]'s
/// own magnitude) never reaches the far shore at all, so there is no
/// "mostly made it" state to model honestly — either the individual's
/// own real energy covers the real cost, or it doesn't survive trying.
/// The individual's `region` is left unchanged in this case (it never
/// made it across), matching how `attempt_boundary_crossing`'s own
/// failure cases never move the individual either.
fn attempt_maritime_crossing(
    individual: &mut SimIndividual,
    direction: Direction,
    destination_region: RegionId,
    route: WaterRoute,
) -> bool {
    let held_object = individual.held_object;
    let cost = maritime_crossing_cost(route.distance, held_object.as_ref());
    if individual.biology.energy() >= cost {
        let _ = individual.biology.adjust_energy(-cost);
        if held_object.is_some_and(|props| qualifies_for_sailing(&props)) {
            individual.wear_held_object(TOOL_WEAR_PER_USE);
        }
        individual.region = destination_region;
        individual.position = maritime_landing_position(individual.position, direction);
        true
    } else {
        let capacity = individual.biology.energy_capacity();
        let _ = individual.biology.adjust_energy_capacity(-capacity);
        false
    }
}

/// Fraction of an individual's own inherited `lifespan_ticks` at which
/// [`apply_lifetime_brain_conversion`] fires once, per individual, per
/// run (SPEC-cognitive-evolution.md §24.7's
/// `evolution::lifetime_conversion::convert_brain` — real, tested,
/// versioned brain-swap machinery that, before this task, had no live
/// caller anywhere in this workspace's deployable binary). The
/// midpoint of an individual's own real life is a defensible,
/// non-arbitrary moment to re-run a brain through its own
/// snapshot/restore round trip — but *why 0.5 specifically* has no
/// real backing data (no measurement here suggests a Q-table benefits
/// from a refresh at any particular life fraction); this is the same
/// "placeholder, uncalibrated" status as every other tunable constant
/// in this file (`TOOL_WEAR_PER_USE`, `MINIMUM_HUNTING_SHARPNESS`,
/// `WOOD_FUEL_PER_IGNITION`).
///
/// **What actually happens when this fires, honestly stated:** this
/// workspace's entire live population (`applications/region-node`) is
/// `brain_tabular::TabularBrain` — nothing else is ever constructed
/// anywhere in that binary's real tick loop. Since
/// [`apply_lifetime_brain_conversion`] always calls `convert_brain`
/// with `target` set to the individual's own current
/// `BrainArchitecture` (there is no second live architecture to
/// convert *to*), every real call this constant ever triggers takes
/// `convert_brain`'s same-architecture path: a genuine decode/re-encode
/// of the individual's real Q-table through
/// `TabularBrain::snapshot`/`from_snapshot`, with every learned value
/// preserved exactly (`weights_transferred: true`) — real work (the
/// table is actually serialized and actually re-deserialized), but not
/// "this individual's architecture evolves," which it never does in
/// this population. The general cross-architecture path `convert_brain`
/// also implements is now live-reachable and will perform a real
/// architecture swap the moment a second architecture ever exists in
/// live play; today it simply never gets exercised here.
///
/// **Checkpoint-restart limitation, accepted:** detected as a
/// `before`/`after` `age_ticks()` crossing within one tick (see the
/// call site), not a stored per-individual flag — so an individual
/// restored from a checkpoint already past this fraction of its own
/// lifespan never crosses it again in this process and simply never
/// gets a real lifetime conversion. Narrower, not incorrect: the same
/// accepted "a restart can only start counting again from where it
/// resumes" tradeoff `RegionPopulation::pregnancies`/`death_ticks`
/// already document in `applications/region-node`.
const LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION: f32 = 0.5;

/// Runs `individual`'s current brain through
/// `evolution::lifetime_conversion::convert_brain` and installs the
/// result back into `individual.brain` — the real wiring point
/// [`LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION`]'s doc comment
/// describes. `target` is always the individual's own current
/// architecture, read straight off its own fresh snapshot, since this
/// population never holds a second architecture to convert *to* — see
/// that constant's doc comment for the full honesty accounting.
///
/// `seed` is the individual's own id — the same deterministic-reseed-
/// on-restore convention `applications/region-node`'s checkpoint-
/// restore path (`record_to_individual`) already uses for the
/// identical `TabularBrain::from_snapshot` call: restoring a brain
/// never recovers pre-restore RNG state, only deterministic Q-values,
/// so reusing the same seed on every real milestone an individual ever
/// crosses is exactly as real/deterministic as a checkpoint restart
/// already is, not a new category of nondeterminism.
///
/// Returns whether the conversion actually happened. `convert_brain`
/// can only fail here if the individual's own `snapshot()` isn't
/// decodable by its own tagged architecture's `from_snapshot` — a real
/// bug in that brain implementation, not a condition this live tick
/// loop should crash the whole simulation over, so a failure simply
/// leaves `individual.brain` untouched for this tick.
///
/// **Known, accepted limitation:** `convert_brain`'s own
/// same-architecture path always decodes/constructs with
/// `TabularConfig::default()` — `convert_brain`'s public signature has
/// no config-injection parameter, so it cannot be handed this node's
/// own configured `tabular_config`
/// (`PopulationConfig::max_q_table_entries`, settable via
/// `--max-q-table-entries=`). For a node running at the default
/// capacity (`TabularConfig::default().max_q_table_entries ==
/// PopulationConfig::default().max_q_table_entries == 500`, the common
/// case) this is invisible. For a node explicitly configured away from
/// that default, a converted individual's Q-table capacity bound
/// silently reverts to 500 from that point in its life onward.
/// Extending `convert_brain`'s signature to accept a per-architecture
/// config override is real, separate work this task's narrow "wire the
/// existing mechanism into one real tick-loop trigger" scope doesn't
/// justify.
fn apply_lifetime_brain_conversion(individual: &mut SimIndividual) -> bool {
    let snapshot = individual.brain.snapshot();
    let target = snapshot.architecture;
    match convert_brain(&snapshot, target, individual.id.value()) {
        Ok((brain, _record)) => {
            individual.brain = brain;
            true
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
    topology: &WorldTopology,
    boundary_config: &BoundaryConfig,
    metabolic_config: &MetabolicConfig,
    tick: u64,
) -> TickOutcome {
    if !individual.biology.is_alive() {
        // Reset, not just leave stale: a corpse's `last_action`/
        // `last_reward` must never be read by `apply_tick_social_
        // interactions`/`apply_tick_communication` as "this tick's real
        // choice/outcome" — see those fields' own doc comments.
        individual.last_action = None;
        individual.last_reward = 0.0;
        return TickOutcome {
            alive: false,
            migrated: false,
            ..TickOutcome::default()
        };
    }

    let observation = {
        let region = region_runtime(regions, individual.region);
        // `Rotate`'s real behavioral consequence (beyond the `facing`
        // state change itself — see that field's doc comment): the
        // single forage signal a forager senses is biased toward
        // whichever way it's currently facing, via
        // `nearest_within_facing_bias` — see that function's doc
        // comment for the exact mechanism and why it's a separate
        // function from the plain, still-unbiased `nearest_within`
        // every other real caller in this workspace keeps using
        // unchanged.
        let forage_signal = region.food.nearest_within_facing_bias(
            individual.position.x,
            individual.position.y,
            FOOD_SENSING_RANGE,
            individual.facing,
        );
        let spatial_signal = spatial_memory_signal(individual.position, &individual.spatial_memory);
        sense(&individual.biology, forage_signal, spatial_signal)
    };
    let action = individual.brain.decide(&observation);
    // Recorded *before* movement/consequences below so
    // `apply_tick_social_interactions` can later read exactly what this
    // individual chose this tick — see `last_action`'s own doc comment
    // for why this can't just be threaded through `TickOutcome`.
    individual.last_action = Some(action.kind);
    // `Rotate`'s real, immediate, deterministic state change — see
    // `facing`'s own field doc for why this is a direct write here
    // rather than a gated mutator method. Every other action leaves
    // `facing` exactly as it was, same "untouched unless this specific
    // action says otherwise" shape `held_object` already has for every
    // action besides `Grasp`/`Release`/`Manipulate`.
    if let ActionKind::Rotate(direction) = action.kind {
        individual.facing = direction;
    }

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
            topology,
            boundary_config,
        )
    } else {
        false
    };

    let (crafted_object, fire_ignited) = apply_tick_discovery(individual, regions, action);

    let before = individual.biology;
    let held_object = individual.held_object();
    let ingest_outcome = {
        let region = region_runtime_mut(regions, individual.region);
        // Real per-tile ambient lookup (Task T1.3) — the individual's
        // own current tile, same position `food`/`raw_materials` are
        // already looked up at. Task T2.3 extends this: a real, nearby
        // lit `FireGrid` entry overrides the tile's raw ambient via
        // `FireGrid::effective_ambient_near` before thermal drift ever
        // sees it, so a fire genuinely warms a real individual standing
        // near it instead of only existing as an inert entity.
        let tile = region.map.tile_at(individual.position.x, individual.position.y);
        let raw_ambient_temperature = tile.temperature;
        let thermal_buffer_coefficient = tile.terrain.thermal_buffer_coefficient();
        let ambient_temperature = region.fire.effective_ambient_near(
            individual.position.x,
            individual.position.y,
            raw_ambient_temperature,
        );
        // Task T3.2: the same real nearby-fire lookup, but the fire's
        // own remaining-fuel fact rather than the boosted ambient —
        // this is the real "is there a lit fire near this position, and
        // how intense/long-burning is it" query the cooking mechanism
        // needs, at the exact same position/heat-radius rule the
        // thermal lookup above already uses.
        let nearby_fire_remaining_fuel = region
            .fire
            .nearby_fire_remaining_fuel(individual.position.x, individual.position.y);
        // SPEC-energy-and-nutrition.md's thirst/drinking gap-closing
        // task: the same real per-tile terrain lookup ambient_temperature
        // already needed above, checked against [`water_passable_tile_nearby`]'s
        // 3x3 neighbourhood rule.
        let near_drinkable_water = water_passable_tile_nearby(&region.map, individual.position);
        apply_tick_biology(
            &mut individual.biology,
            individual.traits.lifespan_ticks,
            action,
            individual.position,
            &mut region.food,
            near_drinkable_water,
            metabolic_config,
            held_object,
            ambient_temperature,
            thermal_buffer_coefficient,
            nearby_fire_remaining_fuel,
            tick,
            individual.id.value(),
        )
    };
    if ingest_outcome.consumed > 0.0 {
        individual.spatial_memory.remember(
            (individual.position.x as i32, individual.position.y as i32),
            ingest_outcome.consumed,
            tick,
        );
    }
    // Task's real durability wear site (a): a real hunting-tool-
    // qualified `Ingest` just consumed a held tool's structural
    // integrity — see `TOOL_WEAR_PER_USE`'s doc comment. Checked
    // *after* `apply_tick_biology` returns rather than threading a
    // mutable `held_object` reference into that function: `held_object`
    // is already read once, by value, before that call (see
    // `held_object` above) — the exact same real fact
    // `tool_assisted_hunt_succeeded` reports is derived from, so there
    // is no race between what qualified the hunt and what wears here.
    if ingest_outcome.tool_assisted_hunt_succeeded {
        individual.wear_held_object(TOOL_WEAR_PER_USE);
    }
    let after = individual.biology;

    // Real age-based life-stage milestone (see
    // `LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION`'s doc comment for
    // the full honesty accounting): fires at most once per individual,
    // detected as a crossing between this tick's `before`/`after`
    // `age_ticks()` rather than a stored per-individual flag, since
    // `age_ticks` only ever increases by exactly `1.0` per live tick
    // (see `apply_tick_biology`'s own `advance_age` call) — a crossing
    // can only ever happen on one real tick in an individual's whole
    // life. Gated on `after.is_alive()` so a tick that kills the
    // individual outright never bothers converting a brain that's
    // about to stop mattering.
    let milestone = LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION * individual.traits.lifespan_ticks;
    let crossed_milestone_this_tick = before.age_ticks() < milestone && after.age_ticks() >= milestone;
    let brain_converted =
        after.is_alive() && crossed_milestone_this_tick && apply_lifetime_brain_conversion(individual);

    let delta = BiologicalDelta::between(&before, &after);
    let reward = calculate_reward(&delta, &RewardWeights::default());
    // Recorded *before* the terminal/non-terminal branch below so
    // `apply_tick_communication` can later read exactly what real
    // outcome this individual experienced this tick, regardless of
    // whether it's still alive afterward — see `last_reward`'s own doc
    // comment for why this can't just be threaded through `TickOutcome`.
    individual.last_reward = reward;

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
        tool_assisted_hunt_succeeded: ingest_outcome.tool_assisted_hunt_succeeded,
        scavenged_carrion: ingest_outcome.scavenged_carrion,
        crafted_object,
        fire_ignited,
        harvested: ingest_outcome.consumed > 0.0,
        drove_to_exactly_zero: ingest_outcome.drove_to_exactly_zero,
        cooked: ingest_outcome.cooked,
        burnt: ingest_outcome.burnt,
        dehydration_fatal: ingest_outcome.dehydration_fatal,
        brain_converted,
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
        .map(|founder| {
            SimIndividual::new(
                founder.id,
                region_id,
                start,
                founder.traits,
                founder.biology,
                brain_factory(seed ^ founder.id.value().wrapping_mul(0x9E3779B97F4A7C15)),
                None,
                memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
                None,
                InteractionHistory::new(InteractionHistoryConfig::default()),
                memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use biology::Sex;
    use motor::Direction;
    use std::cell::RefCell;
    use std::rc::Rc;

    // --- central_passable_tile ---

    #[test]
    fn central_passable_tile_is_deterministic_for_the_same_region() {
        let region = RegionRuntime::generate(1, RegionId::new(0)).map;
        assert_eq!(
            central_passable_tile(&region),
            central_passable_tile(&region)
        );
    }

    // --- RegionRuntime::generate_at ---

    #[test]
    fn generate_at_places_tiles_at_the_given_origin_not_the_flat_grid_default() {
        let origin = geography::GlobalPosition { x: 1000, y: 2000 };
        let runtime = RegionRuntime::generate_at(1, RegionId::new(0), origin);
        let tile = runtime.map.tile_at(0, 0);
        assert_eq!(tile.position, origin);
    }

    #[test]
    fn generate_at_matches_generate_region_at_exactly() {
        let origin = geography::GlobalPosition { x: 320, y: 64 };
        let runtime = RegionRuntime::generate_at(7, RegionId::new(3), origin);
        let expected_map = geography::generate_region_at(
            7,
            RegionId::new(3),
            origin,
            &geography::NoiseConfig::default(),
            &geography::TerrainThresholds::default(),
        );
        assert_eq!(runtime.map, expected_map);
    }

    #[test]
    fn generate_at_with_region_origin_matches_plain_generate() {
        let region_id = RegionId::new(2);
        let via_generate = RegionRuntime::generate(42, region_id);
        let via_generate_at =
            RegionRuntime::generate_at(42, region_id, geography::region_origin(region_id));
        assert_eq!(via_generate.map, via_generate_at.map);
    }

    #[test]
    fn central_passable_tile_is_always_a_real_passable_tile() {
        for seed in 1..20 {
            let region = RegionRuntime::generate(seed, RegionId::new(0)).map;
            let tile = central_passable_tile(&region);
            assert!(
                region.tile_at(tile.x, tile.y).terrain.is_passable(),
                "seed {seed}: central_passable_tile returned an impassable tile"
            );
        }
    }

    #[test]
    fn central_passable_tile_never_lands_further_from_center_than_the_nearest_real_passable_tile(
    ) {
        let center = (REGION_SIZE / 2) as i64;
        for seed in 1..20 {
            let region = RegionRuntime::generate(seed, RegionId::new(0)).map;
            let found = central_passable_tile(&region);
            let found_distance = (found.x as i64 - center)
                .abs()
                .max((found.y as i64 - center).abs());
            let mut true_nearest = i64::MAX;
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE {
                    if region.tile_at(x, y).terrain.is_passable() {
                        let distance =
                            (x as i64 - center).abs().max((y as i64 - center).abs());
                        true_nearest = true_nearest.min(distance);
                    }
                }
            }
            assert_eq!(
                found_distance, true_nearest,
                "seed {seed}: central_passable_tile found distance {found_distance} from \
                 center, but the true nearest passable tile is at distance {true_nearest}"
            );
        }
    }

    // --- Real-hardware memory budget: neighbor-terrain preloading ---

    /// `region-node`'s `insert_neighbor_terrain` (SPEC-colonization-and-
    /// migration.md Task M1.1, extended to water neighbors by this
    /// session's `--topology` deployment work) preloads a real, full-
    /// density `RegionRuntime` for every direct neighbor — real memory,
    /// not free, and never checked against the ESP32-S3's real 8 MiB
    /// PSRAM budget until now (`docs/hardware/flash-and-memory-
    /// budget.md`'s own analysis predates neighbor-terrain preloading
    /// entirely — it only ever budgeted Q-tables). `geography::Tile`'s
    /// real measured size (32 bytes, confirmed via a throwaway
    /// `size_of` probe, not guessed) times `REGION_SIZE * REGION_SIZE`
    /// is `RegionMap`'s own dominant, exact heap cost; `ForagingGrid`/
    /// `RawMaterialGrid`/`FireGrid` are real but comparatively small
    /// (sparse, placement-probability-gated, and `FireGrid` starts
    /// completely empty at world-gen) — included here as a documented,
    /// deliberately generous flat estimate per neighbor, not measured
    /// exactly, since `RegionMap` alone already dominates the total by
    /// more than 10x.
    ///
    /// The worst-case neighbor count is computed from the real
    /// `WorldTopology::diagram_reference()` graph itself (not hand-
    /// counted and hard-coded, so this can never silently drift out of
    /// sync with a future edit to that topology) — every region's real
    /// land-edge-count plus water-edge-count, maximized over all 10
    /// regions.
    #[test]
    fn neighbor_terrain_preloading_worst_case_fits_the_esp32_s3_psram_budget_with_headroom() {
        const REGION_MAP_TILE_BYTES: usize = 32; // geography::Tile, measured via std::mem::size_of
        const REGION_MAP_BYTES: usize =
            REGION_MAP_TILE_BYTES * (REGION_SIZE * REGION_SIZE) as usize;
        // Deliberately generous flat per-neighbor estimate for
        // ForagingGrid/RawMaterialGrid/FireGrid combined — not measured
        // exactly (see this test's own doc comment for why RegionMap's
        // exact cost already dominates enough that a precise number
        // here wouldn't change the conclusion).
        const SPARSE_GRIDS_ESTIMATE_BYTES: usize = 40_000;
        const PER_NEIGHBOR_BYTES: usize = REGION_MAP_BYTES + SPARSE_GRIDS_ESTIMATE_BYTES;

        let topology = WorldTopology::diagram_reference();
        let max_neighbor_count = (0..10)
            .map(|index| {
                let region = identifiers::RegionId::new(index);
                [
                    Direction::North,
                    Direction::South,
                    Direction::East,
                    Direction::West,
                ]
                .iter()
                    .filter(|&&direction| {
                        topology.neighbor(region, direction).is_some()
                            || topology.water_neighbor(region, direction).is_some()
                    })
                    .count()
            })
            .max()
            .expect("diagram_reference always has at least one region");

        const ESP32_S3_PSRAM_BYTES: usize = 8 * 1024 * 1024;
        // Same half-PSRAM headroom standard brain-tabular's own pinned
        // ESP32 test already holds Q-tables to — neighbor-terrain
        // preloading must fit in the *other* half alongside the
        // consensus log/network buffers/population growth that half
        // was always meant to cover, not eat into the Q-table budget's
        // own already-tight half.
        const HEADROOM_BUDGET_BYTES: usize = ESP32_S3_PSRAM_BYTES / 2;

        let worst_case_total = PER_NEIGHBOR_BYTES * max_neighbor_count;

        assert!(
            worst_case_total < HEADROOM_BUDGET_BYTES,
            "worst case {max_neighbor_count} preloaded neighbors x {:.1} KiB each = {:.2} MiB \
             -- must stay comfortably under the {:.0} MiB non-Q-table half of the ESP32-S3's \
             {} MiB PSRAM",
            PER_NEIGHBOR_BYTES as f64 / 1024.0,
            worst_case_total as f64 / (1024.0 * 1024.0),
            HEADROOM_BUDGET_BYTES as f64 / (1024.0 * 1024.0),
            ESP32_S3_PSRAM_BYTES / (1024 * 1024),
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

    /// Searches a range of seeds/tiles (dense placement, to maximize
    /// the odds of finding `kind` quickly) for a real, generated patch
    /// of exactly `kind`, returning a fresh grid plus its position.
    /// Used by Task D1.4's tests, which need a specific *live hunted*
    /// (`AnimalBiomass`/`Fish`) or `Carrion` kind at a known position,
    /// not just "any patch."
    fn grid_with_a_guaranteed_patch_of_kind(
        region: &RegionMap,
        starting_seed: u64,
        kind: ResourceKind,
    ) -> (ForagingGrid, LocalPosition) {
        let config = ForagingConfig {
            placement_probability: 1.0,
            ..ForagingConfig::default()
        };
        for seed in starting_seed..starting_seed + 500 {
            let mut probe = ForagingGrid::generate(region, &config, seed);
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE {
                    let (_, found) = probe.consume_at_with_kind(x, y, 0.0);
                    if found == Some(kind) {
                        let grid = ForagingGrid::generate(region, &config, seed);
                        return (grid, LocalPosition { x, y });
                    }
                }
            }
        }
        panic!(
            "no seed in range placed a {kind:?} patch at placement_probability 1.0 — \
             foraging_kinds_for's weights may have changed"
        );
    }

    /// A held object comfortably over both `MINIMUM_HUNTING_SHARPNESS`
    /// and `MINIMUM_HUNTING_HARDNESS` — a real "qualifying tool" fixture
    /// for tests that don't care about the exact sharpness value, only
    /// that it qualifies.
    fn qualifying_held_object() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 1.0, 0.8, 0.9, 0.0, 1.0)
            .expect("fixed sample values are always valid")
    }

    /// A held object that fails to qualify specifically on sharpness —
    /// "a plain rock": high hardness (it's a real, solid rock), but
    /// below `MINIMUM_HUNTING_SHARPNESS`. Mirrors the spec's own framing
    /// of the design decision this threshold encodes.
    fn plain_rock_held_object() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 1.0, 0.85, 0.1, 0.0, 1.0)
            .expect("fixed sample values are always valid")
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

        // A qualifying held object is supplied so this test's outcome
        // doesn't depend on which `ResourceKind`
        // `grid_with_a_guaranteed_patch` happened to find (it could be
        // a live hunted kind, which would otherwise hard-fail per Task
        // D1.4 — see the dedicated hard-fail tests below for that case
        // specifically).
        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            // No thermal drift exercised in this test: ambient equal
            // to the ideal midpoint and a zero buffer coefficient both
            // guarantee a zero drift step regardless of each other.
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert!(bio.hunger() < before.hunger());
        assert!(bio.energy() > before.energy());
    }

    /// SPEC-energy-and-nutrition.md Success Criterion 2: a real `Ingest`
    /// measurably recovers `energy_capacity`. Starts from a reduced
    /// capacity (not the founder default `1.0`, which would make
    /// restoration unobservable — nothing can go higher than `1.0`
    /// anyway) so the recovery is directly visible.
    #[test]
    fn ingest_at_a_real_food_patch_restores_energy_capacity() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_energy_capacity(-0.5).unwrap();
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert!(
            bio.energy_capacity() > before.energy_capacity(),
            "a successful Ingest must measurably raise energy_capacity: before {}, after {}",
            before.energy_capacity(),
            bio.energy_capacity()
        );
    }

    /// Success Criterion 2's explicit "capped at 1.0": an individual
    /// already at full capacity must stay at exactly `1.0` after a
    /// successful Ingest, never overflowing past it.
    #[test]
    fn ingest_never_pushes_energy_capacity_above_one() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

        let mut bio = BiologicalState::founder(Sex::Female);
        assert_eq!(bio.energy_capacity(), 1.0);

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert_eq!(bio.energy_capacity(), 1.0);
    }

    /// SPEC-energy-and-nutrition.md Task E4.1: an Ingest beyond
    /// "immediate need" (defined as: this individual's own
    /// `energy_capacity` was already at its `1.0` ceiling, so the
    /// restoration this Ingest would have produced has nowhere of its
    /// own to go) measurably deposits that overflow into
    /// `carried_resources`.
    #[test]
    fn ingest_at_full_capacity_deposits_real_surplus_into_carried_resources() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

        let mut bio = BiologicalState::founder(Sex::Female);
        assert_eq!(bio.energy_capacity(), 1.0);
        assert_eq!(bio.carried_resources(), 0.0);

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert!(
            bio.carried_resources() > 0.0,
            "an Ingest at full capacity must deposit a real surplus, got {}",
            bio.carried_resources()
        );
        assert_eq!(
            bio.energy_capacity(),
            1.0,
            "the individual's own capacity must still be capped at 1.0, not exceeded"
        );
    }

    /// Task E4.1's other acceptance criterion: an Ingest that doesn't
    /// exceed immediate need (capacity was already below `1.0` and the
    /// restoration doesn't push it past the ceiling) deposits nothing —
    /// a real, reachable zero case, not merely "less."
    #[test]
    fn ingest_below_full_capacity_deposits_no_surplus() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let (mut food, patch_position) = grid_with_a_guaranteed_patch(&region_map, 50);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_energy_capacity(-0.5).unwrap(); // real deficit to absorb the restoration

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            patch_position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert_eq!(
            bio.carried_resources(),
            0.0,
            "an Ingest that stays within this individual's own capacity deficit must deposit \
             nothing"
        );
        assert!(bio.energy_capacity() > 0.5, "capacity itself must still have risen");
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
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert!((bio.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs() < 1e-6);
    }

    // --- Thirst/drinking gap-closing task ---

    #[test]
    fn apply_tick_biology_always_applies_passive_thirst_rise() {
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
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::NoOp,
            },
            LocalPosition { x: 0, y: 0 },
            &mut empty,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert!((bio.thirst() - (before.thirst() + THIRST_PER_TICK)).abs() < 1e-6);
    }

    #[test]
    fn apply_tick_biology_an_ingest_near_drinkable_water_reduces_thirst() {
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
        bio.adjust_thirst(0.5).unwrap();
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            LocalPosition { x: 0, y: 0 },
            &mut empty,
            true,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            None,
            0,
            0,
        );

        // Net of this same tick's passive rise, same assertion shape
        // `ingest_at_a_real_food_patch_restores_both_hunger_and_energy`
        // already uses for hunger/energy.
        assert!(
            bio.thirst() < before.thirst(),
            "a drink must outweigh this tick's own passive thirst rise, got {} vs before {}",
            bio.thirst(),
            before.thirst()
        );
    }

    #[test]
    fn apply_tick_biology_an_ingest_with_no_drinkable_water_nearby_does_not_reduce_thirst() {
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
        bio.adjust_thirst(0.5).unwrap();
        let before = bio;

        apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            LocalPosition { x: 0, y: 0 },
            &mut empty,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            None,
            0,
            0,
        );

        assert!((bio.thirst() - (before.thirst() + THIRST_PER_TICK)).abs() < 1e-6);
    }

    #[test]
    fn apply_tick_biology_sustained_maximum_thirst_eventually_reports_a_fatal_dehydration_call() {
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
        bio.adjust_thirst(1.0).unwrap();

        let mut saw_fatal = false;
        for tick in 0..20_000u64 {
            let outcome = apply_tick_biology(
                &mut bio,
                1_000_000.0,
                ActionIntent {
                    kind: ActionKind::NoOp,
                },
                LocalPosition { x: 0, y: 0 },
                &mut empty,
                false,
                &MetabolicConfig::default(),
                None,
                0.5,
                0.0,
                None,
                tick,
                0,
            );
            if outcome.dehydration_fatal {
                saw_fatal = true;
                break;
            }
            if !bio.is_alive() {
                break;
            }
            // Keep hunger pinned at zero every tick: this test isolates
            // thirst's own health-damage mechanism, which would
            // otherwise be masked by starvation (energy_capacity
            // reaching zero, a completely different fatal mechanism)
            // firing first over a 20,000-tick window — same "neutralize
            // every other vital" discipline
            // `regularly_fed_individuals_do_not_starve_over_a_long_run`
            // (biology::metabolism) already uses in reverse.
            let _ = bio.adjust_hunger(-1.0);
        }
        assert!(
            saw_fatal,
            "sustained maximum thirst must eventually produce a real fatal dehydration call"
        );
        assert!(!bio.is_alive());
        assert_eq!(
            bio.energy_capacity(),
            1.0,
            "dehydration must never touch energy_capacity — only health"
        );
    }

    #[test]
    fn water_passable_tile_nearby_is_true_on_and_adjacent_to_shallow_water_and_coast_but_not_deep_ocean(
    ) {
        let region_id = RegionId::new(0);
        let (seed, position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::ShallowWater
        });
        let map = generate_region(seed, region_id);
        assert!(
            water_passable_tile_nearby(&map, position),
            "standing exactly on a ShallowWater tile must count"
        );

        let (seed, _position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::DeepOcean
        });
        let map = generate_region(seed, region_id);
        // A DeepOcean tile with no ShallowWater/Coast neighbour: search
        // outward from (0,0) rather than assuming the first DeepOcean
        // tile found qualifies, since some DeepOcean tiles do sit next
        // to a Coast tile by construction of how terrain is classified
        // (Coast is the band just above Coast's own max elevation,
        // typically bordering the ocean).
        let interior_deep_ocean = (0..REGION_SIZE).flat_map(|y| (0..REGION_SIZE).map(move |x| (x, y)))
            .find(|&(x, y)| {
                let tile = map.tile_at(x, y);
                tile.terrain == geography::TerrainType::DeepOcean
                    && !water_passable_tile_nearby(&map, LocalPosition { x, y })
            });
        assert!(
            interior_deep_ocean.is_some(),
            "expected at least one DeepOcean tile with no water-passable neighbour on seed {seed}"
        );
        let (x, y) = interior_deep_ocean.unwrap();
        assert!(!water_passable_tile_nearby(
            &map,
            LocalPosition { x, y }
        ));
    }

    #[test]
    fn a_real_individual_standing_on_shallow_water_who_always_ingests_sees_real_thirst_relief() {
        let region_id = RegionId::new(0);
        let (seed, position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::ShallowWater
        });
        let mut regions = discovery_test_regions(region_id, seed);
        let mut individual =
            discovery_test_individual(region_id, ActionKind::Ingest, None, position);
        individual.biology.adjust_thirst(0.9).unwrap();

        for tick in 0..5 {
            advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
        }

        assert!(
            individual.biology.thirst() < 0.9,
            "an individual standing on real water that always Ingests must see its thirst fall, \
             got {}",
            individual.biology.thirst()
        );
    }

    // --- Task D1.4: tool-gated Ingest ---

    /// Acceptance criterion 1: "Hard failure (not merely a penalty) for
    /// live hunted kinds with no qualifying held object — dedicated
    /// test, not inferred from the penalty curve's low end." No held
    /// object at all against a real `AnimalBiomass` patch.
    #[test]
    fn ingest_on_live_animal_biomass_with_no_held_object_is_a_hard_failure() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food, position) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::AnimalBiomass);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        bio.adjust_energy(-0.5).unwrap();
        let before = bio;

        let outcome = apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert_eq!(outcome.consumed, 0.0, "a disqualified hunt must consume nothing");
        assert_eq!(
            outcome,
            IngestOutcome::default(),
            "a hard-failed hunt must report no outcome at all — not an attempt, see \
             IngestOutcome's doc comment for this choice"
        );
        assert!(
            (bio.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs() < 1e-6,
            "hunger must move only by passive drift, never by the failed hunt"
        );
        assert!(
            bio.energy() <= before.energy(),
            "energy must never increase from a hard-failed hunt"
        );
        assert_eq!(
            food.consume_at_with_kind(position.x, position.y, 0.0).0,
            0.0,
            "a hard-failed hunt must not have touched the patch's quantity (re-peeked at 0.0)"
        );
    }

    /// Same hard-failure acceptance criterion, but with a real held
    /// object present that simply doesn't qualify (a "plain rock":
    /// enough hardness, not enough sharpness) — proving the gate checks
    /// the held object's actual properties, not merely "is anything
    /// held at all."
    #[test]
    fn ingest_on_live_fish_with_a_non_qualifying_held_object_is_still_a_hard_failure() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food, position) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Fish);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        let before = bio;

        let outcome = apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(plain_rock_held_object()),
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert_eq!(outcome.consumed, 0.0);
        assert!(!outcome.tool_assisted_hunt_succeeded);
        assert_eq!(outcome.kind, None);
        assert!((bio.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs() < 1e-6);
    }

    /// Mirror image of the hard-failure tests: a qualifying held object
    /// against the same kind of real live-hunted patch must succeed —
    /// confirms the gate isn't unconditionally rejecting `AnimalBiomass`/
    /// `Fish`, only rejecting the no-qualifying-tool case.
    #[test]
    fn ingest_on_live_animal_biomass_with_a_qualifying_held_object_succeeds() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food, position) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::AnimalBiomass);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        bio.adjust_energy(-0.5).unwrap();
        let before = bio;

        let outcome = apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert!(outcome.consumed > 0.0);
        assert!(
            outcome.tool_assisted_hunt_succeeded,
            "a qualifying-tool live hunt must report tool_assisted_hunt_succeeded"
        );
        assert!(!outcome.scavenged_carrion);
        assert_eq!(outcome.kind, Some(ResourceKind::AnimalBiomass));
        assert!(bio.hunger() < before.hunger());
        assert!(bio.energy() > before.energy());
    }

    /// Acceptance criterion 2: "Effort scales continuously with
    /// held-object sharpness/hardness (parametrized test across a range
    /// of values, confirming a curve)." Holding hardness fixed well
    /// above the qualifying floor and varying only sharpness (all above
    /// `MINIMUM_HUNTING_SHARPNESS`, so every trial succeeds), the net
    /// energy gained from an otherwise-identical hunt must increase
    /// monotonically as sharpness increases — the effort-cost curve
    /// `BASE_HUNTED_INGEST_EFFORT_COST`/`materials::apply_effort_multiplier`
    /// actually produces, not just a flat bonus/penalty.
    #[test]
    fn ingest_energy_gain_increases_monotonically_with_held_object_sharpness() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);

        let sharpness_values = [
            MINIMUM_HUNTING_SHARPNESS,
            0.75,
            1.5,
            3.0,
            8.0,
            50.0,
        ];
        let mut energy_gains = Vec::new();
        for &sharpness in &sharpness_values {
            // Fresh patch + fresh biology per trial, so each trial
            // consumes the exact same amount from an identically-full
            // patch — isolating sharpness as the only varying input.
            let (mut food, position) = grid_with_a_guaranteed_patch_of_kind(
                &region_map,
                1,
                ResourceKind::AnimalBiomass,
            );
            let mut bio = BiologicalState::founder(Sex::Female);
            // A founder starts at max (1.0) energy — adjust down first
            // so there's real headroom for a gain to be visible at all
            // (otherwise every trial's "gain" clamps to 0.0 regardless
            // of sharpness, exactly the false negative this comment is
            // here to prevent future edits from reintroducing).
            bio.adjust_energy(-0.5)
                .expect("a founder starts at max energy, so -0.5 always succeeds");
            let before_energy = bio.energy();
            let held = materials::MaterialProperties::new(1.0, 1.0, 1.0, sharpness, 0.0, 1.0)
                .expect("fixed sample values with varying sharpness are always valid");

            let outcome = apply_tick_biology(
                &mut bio,
                100_000.0,
                ActionIntent {
                    kind: ActionKind::Ingest,
                },
                position,
                &mut food,
                false,
                &MetabolicConfig::default(),
                Some(held),
                0.5,
                0.0,
                None,
                0,
                0,
            );
            assert!(
                outcome.consumed > 0.0,
                "every trial's sharpness is at/above the qualifying threshold, so every \
                 trial must succeed"
            );
            energy_gains.push(bio.energy() - before_energy);
        }

        for window in energy_gains.windows(2) {
            assert!(
                window[1] > window[0],
                "energy gain must strictly increase with sharpness: {:?} then {:?} \
                 (full curve: {energy_gains:?})",
                window[0],
                window[1]
            );
        }
    }

    /// Acceptance criterion 3: "`Carrion` always succeeds regardless of
    /// held object." No held object at all against a real `Carrion`
    /// patch — must succeed exactly like a gathered kind would, never
    /// hard-failing the way live `AnimalBiomass`/`Fish` would with the
    /// same (lack of) held object.
    #[test]
    fn ingest_on_carrion_with_no_held_object_always_succeeds() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food, position) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Carrion);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        bio.adjust_energy(-0.5).unwrap();
        let before = bio;

        let outcome = apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert!(outcome.consumed > 0.0, "scavenging Carrion must never require a tool");
        assert!(
            outcome.scavenged_carrion,
            "a successful Carrion ingest must report scavenged_carrion"
        );
        assert!(
            !outcome.tool_assisted_hunt_succeeded,
            "scavenging is never reported as a tool-assisted hunt, even hunted-tier"
        );
        assert_eq!(outcome.kind, Some(ResourceKind::Carrion));
        assert!(bio.hunger() < before.hunger());
        assert!(bio.energy() > before.energy());
    }

    /// Fifth real scenario the new `IngestOutcome` fields must cover: a
    /// plain *gathered* kind (never hunted-tier at all) must report
    /// neither `tool_assisted_hunt_succeeded` nor `scavenged_carrion`,
    /// while still reporting its real `kind`/`consumed` — proving those
    /// two flags are specific to their own real triggers, not "anything
    /// that got eaten."
    #[test]
    fn ingest_on_a_gathered_kind_reports_neither_hunt_nor_scavenge_flags() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food, position) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Fruit);

        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(0.5).unwrap();
        let before = bio;

        let outcome = apply_tick_biology(
            &mut bio,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position,
            &mut food,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );

        assert!(outcome.consumed > 0.0, "gathering never requires a tool");
        assert_eq!(outcome.kind, Some(ResourceKind::Fruit));
        assert!(!outcome.tool_assisted_hunt_succeeded);
        assert!(!outcome.scavenged_carrion);
        assert!(bio.hunger() < before.hunger());
    }

    /// Carrion also still benefits from `effort_multiplier` when a tool
    /// IS held, even though it's never required — "a tool helps
    /// scavenging, it just isn't required for it."
    #[test]
    fn ingest_on_carrion_with_a_held_object_yields_more_net_energy_than_without_one() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);

        let (mut food_without, position_without) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Carrion);
        let mut bio_without = BiologicalState::founder(Sex::Female);
        bio_without
            .adjust_energy(-0.5)
            .expect("a founder starts at max energy, so -0.5 always succeeds");
        let before_without = bio_without.energy();
        apply_tick_biology(
            &mut bio_without,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position_without,
            &mut food_without,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );
        let gain_without = bio_without.energy() - before_without;

        let (mut food_with, position_with) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Carrion);
        let mut bio_with = BiologicalState::founder(Sex::Female);
        bio_with
            .adjust_energy(-0.5)
            .expect("a founder starts at max energy, so -0.5 always succeeds");
        let before_with = bio_with.energy();
        apply_tick_biology(
            &mut bio_with,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position_with,
            &mut food_with,
            false,
            &MetabolicConfig::default(),
            Some(qualifying_held_object()),
            0.5,
            0.0,
            // No lit fire nearby in this test — cooking is exercised by
            // its own dedicated tests, not every pre-existing Ingest test.
            None,
            0,
            0,
        );
        let gain_with = bio_with.energy() - before_with;

        assert!(
            gain_with > gain_without,
            "a held tool must still reduce scavenging effort even though it's optional: \
             without={gain_without}, with={gain_with}"
        );
    }

    /// `qualifies_for_hunting` itself, directly: the documented
    /// threshold's exact shape — sharpness is the real gate, the
    /// hardness floor is secondary and only rules out soft materials.
    #[test]
    fn qualifies_for_hunting_requires_both_sharpness_and_hardness_floors() {
        assert!(qualifies_for_hunting(&qualifying_held_object()));
        assert!(
            !qualifies_for_hunting(&plain_rock_held_object()),
            "high hardness alone (a plain rock) must not qualify"
        );
        let sharp_but_soft = materials::MaterialProperties::new(1.0, 1.0, 0.1, 0.9, 0.0, 1.0)
            .expect("fixed sample values are always valid");
        assert!(
            !qualifies_for_hunting(&sharp_but_soft),
            "high sharpness on a too-soft material must not qualify either"
        );
    }

    /// Demonstrates the spec's explicit motivation for this threshold:
    /// `Manipulate`'s real `combine` (max of each input's
    /// sharpness/hardness) can turn two individually-disqualifying
    /// objects into one that qualifies — "a plain rock vs. a combined/
    /// crafted tool should plausibly differ."
    #[test]
    fn combining_two_non_qualifying_objects_can_produce_a_qualifying_tool() {
        let dull_but_hard = materials::MaterialProperties::new(1.0, 1.0, 0.9, 0.1, 0.0, 1.0)
            .expect("fixed sample values are always valid");
        let sharp_but_soft = materials::MaterialProperties::new(1.0, 1.0, 0.1, 0.9, 0.0, 1.0)
            .expect("fixed sample values are always valid");
        assert!(!qualifies_for_hunting(&dull_but_hard));
        assert!(!qualifies_for_hunting(&sharp_but_soft));

        let combined = materials::interactions::combine(dull_but_hard, sharp_but_soft);
        assert!(
            qualifies_for_hunting(&combined),
            "combining a hard handle with a sharp edge must qualify where neither did alone"
        );
    }

    /// `qualifies_for_sailing` itself, directly: the documented
    /// threshold's exact shape — buoyancy is the real gate, the volume
    /// floor is secondary and only rules out something too small to
    /// carry a person.
    #[test]
    fn qualifies_for_sailing_requires_both_buoyancy_and_volume_floors() {
        let good_boat = materials::MaterialProperties::new(1.0, 1.0, 0.2, 0.0, 0.55, 0.5)
            .expect("fixed sample values are always valid");
        assert!(qualifies_for_sailing(&good_boat));

        let buoyant_but_tiny = materials::MaterialProperties::new(1.0, 0.1, 0.2, 0.0, 0.55, 0.5)
            .expect("fixed sample values are always valid");
        assert!(
            !qualifies_for_sailing(&buoyant_but_tiny),
            "high buoyancy alone on something too small must not qualify"
        );

        let large_but_not_buoyant = materials::MaterialProperties::new(1.0, 1.0, 0.2, 0.0, 0.1, 0.5)
            .expect("fixed sample values are always valid");
        assert!(
            !qualifies_for_sailing(&large_but_not_buoyant),
            "a large object with too little buoyancy must not qualify either"
        );
    }

    /// Success Criterion 5: a single raw Forest-sourced object only
    /// marginally/inconsistently qualifies. Forest's real buoyancy
    /// range is `0.2..0.6` (confirmed directly against
    /// `ecology::raw_materials::material_range_for`'s own Forest match
    /// arm, not assumed) — it straddles `MINIMUM_SAILING_BUOYANCY`
    /// (`0.4`), so whether any single real sample from that range
    /// qualifies depends purely on where in the range it happened to
    /// land, exactly the "marginal/inconsistent" framing the spec asks
    /// for.
    #[test]
    fn a_single_raw_forest_buoyancy_sample_is_marginal_and_inconsistent() {
        let below_threshold = materials::MaterialProperties::new(1.0, 0.5, 0.2, 0.0, 0.3, 0.5)
            .expect("fixed sample values are always valid");
        let above_threshold = materials::MaterialProperties::new(1.0, 0.5, 0.2, 0.0, 0.55, 0.5)
            .expect("fixed sample values are always valid");
        assert!(
            !qualifies_for_sailing(&below_threshold),
            "0.3 buoyancy, comfortably inside Forest's real 0.2..0.6 range, must not qualify alone"
        );
        assert!(
            qualifies_for_sailing(&above_threshold),
            "0.55 buoyancy, equally inside Forest's real range, must qualify alone — the same \
             terrain produces both outcomes depending on the real sample"
        );
    }

    /// Success Criterion 5's other half: a real `combine`d object
    /// reliably qualifies. Unlike `qualifies_for_hunting`'s combine
    /// (max of sharpness/hardness, so two individually-disqualifying
    /// inputs can both be rescued), buoyancy is volume-weighted
    /// (see `qualifies_for_sailing`'s own doc comment for the honest
    /// asymmetry) — so this demonstrates the real mechanism that
    /// *does* apply: a marginal piece too buoyancy-poor to qualify
    /// alone, lashed to an already-qualifying piece, reliably produces
    /// a combined boat that still clears the bar, weighted toward the
    /// better piece.
    #[test]
    fn combining_a_marginal_forest_piece_with_a_qualifying_one_reliably_produces_a_qualifying_boat() {
        let marginal = materials::MaterialProperties::new(1.0, 0.3, 0.2, 0.0, 0.3, 0.5)
            .expect("fixed sample values are always valid");
        let good = materials::MaterialProperties::new(1.0, 0.9, 0.2, 0.0, 0.55, 0.5)
            .expect("fixed sample values are always valid");
        assert!(
            !qualifies_for_sailing(&marginal),
            "too buoyancy-marginal to qualify alone"
        );
        assert!(qualifies_for_sailing(&good), "already qualifies alone");

        let combined = materials::interactions::combine(marginal, good);
        assert!(
            qualifies_for_sailing(&combined),
            "lashing a marginal piece of wood to an already-buoyant one must still reliably \
             produce a qualifying boat: combined buoyancy {}, volume {}",
            combined.buoyancy,
            combined.volume
        );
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
                raw_materials: RawMaterialGrid::generate(&map, &RawMaterialConfig::default(), 3),
                fire: FireGrid::new(FireConfig::default()),
                predators: PredatorGrid::new(PredatorConfig::default()),
                map,
            },
        );
        let mut individual = SimIndividual::new(
            IndividualId::new(1),
            region_id,
            LocalPosition {
                x: REGION_SIZE - 1,
                y: 0,
            },
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(AlwaysMoveEast),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );

        for tick in 0..20 {
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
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

    /// Success Criterion 2: a real individual at a real coastal edge,
    /// attempting a short water crossing with no held object, succeeds
    /// and survives — proven through a real `advance_individual_one_tick`
    /// call, not asserted from the cost formula alone.
    #[test]
    fn a_real_individual_survives_a_short_real_water_crossing_with_no_held_object() {
        let region_id = RegionId::new(2); // founding continent's coastal region, C
        let destination = RegionId::new(3); // second island, D
        let topology = WorldTopology::diagram_reference();
        let mut regions = discovery_test_regions(region_id, 11);
        regions.insert(destination, RegionRuntime::generate(11, destination));
        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Move(Direction::East),
            None,
            LocalPosition {
                x: REGION_SIZE - 1,
                y: 5,
            },
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &topology,
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(outcome.alive, "a short real swim must be survivable");
        assert_eq!(
            individual.region, destination,
            "a successful crossing must actually move the individual to the far shore"
        );
        assert!(
            individual.biology.energy() < 1.0,
            "a real swim must cost real energy, not be free"
        );
        assert!(
            individual.biology.energy() > 0.0,
            "a short crossing must not drain all of a founder's real energy"
        );
    }

    /// Success Criterion 3: the same individual attempting a real
    /// *long* water crossing with no held object measurably fails to
    /// survive it — a real, attributable consequence (Decision 2's
    /// chosen `energy_capacity` collapse), not a silent block.
    #[test]
    fn a_real_individual_does_not_survive_a_long_real_water_crossing_with_no_held_object() {
        let region_id = RegionId::new(0); // founding continent, A
        let destination = RegionId::new(5); // remote island, F
        let topology = WorldTopology::diagram_reference();
        let mut regions = discovery_test_regions(region_id, 13);
        regions.insert(destination, RegionRuntime::generate(13, destination));
        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Move(Direction::North),
            None,
            LocalPosition { x: 5, y: 0 },
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &topology,
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            !outcome.alive,
            "a swimmer attempting a crossing it cannot afford must really die, not be silently \
             blocked"
        );
        assert_eq!(
            individual.biology.energy_capacity(),
            0.0,
            "the honest consequence is a real energy_capacity collapse, the same starvation \
             pathway sustained hunger already uses"
        );
        assert_eq!(
            individual.region, region_id,
            "an individual that drowns never actually reaches the far shore"
        );
    }

    /// Success Criterion 4: a real individual holding a real object
    /// that passes `qualifies_for_sailing` attempts the exact same long
    /// crossing that killed the swimmer in Criterion 3, and survives —
    /// proven end-to-end through a real tick, not asserted from the
    /// cost formula alone.
    #[test]
    fn a_real_individual_holding_a_qualifying_boat_survives_the_same_long_crossing_that_killed_the_swimmer(
    ) {
        let region_id = RegionId::new(0); // founding continent, A
        let destination = RegionId::new(5); // remote island, F
        let topology = WorldTopology::diagram_reference();
        let mut regions = discovery_test_regions(region_id, 13);
        regions.insert(destination, RegionRuntime::generate(13, destination));
        let boat = materials::MaterialProperties::new(2.0, 1.0, 0.2, 0.0, 0.5, 1.0)
            .expect("fixed sample values are always valid");
        assert!(qualifies_for_sailing(&boat), "fixture must actually qualify");
        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Move(Direction::North),
            Some(boat),
            LocalPosition { x: 5, y: 0 },
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &topology,
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            outcome.alive,
            "the exact same long crossing that killed a bare-handed swimmer must be survivable \
             with a real qualifying boat"
        );
        assert_eq!(individual.region, destination);
        assert!(individual.biology.energy() > 0.0);
    }

    fn held_object_test_individual(alive: bool) -> SimIndividual {
        let mut biology = BiologicalState::founder(Sex::Female);
        if !alive {
            biology
                .adjust_health(-1.0)
                .expect("a founder starts alive, so the first adjustment always succeeds");
            assert!(!biology.is_alive(), "health at 0.0 must mark death");
        }
        SimIndividual::new(
            IndividualId::new(1),
            RegionId::new(0),
            LocalPosition { x: 5, y: 5 },
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology,
            Box::new(brain_tabular::TabularBrain::with_defaults(1)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        )
    }

    fn sample_held_properties() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 1.0, 0.6, 0.8, 0.0, 1.0)
            .expect("fixed sample values are always valid")
    }

    #[test]
    fn grasp_on_an_adjacent_raw_material_object_populates_the_held_slot() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        assert_eq!(individual.held_object(), None);

        let props = sample_held_properties();
        let result = individual.apply_grasp_release(
            ActionIntent {
                kind: ActionKind::Grasp,
            },
            &region,
            &MotorConfig::default(),
            Some(props),
        );

        assert!(result.is_ok());
        assert_eq!(individual.held_object(), Some(props));
    }

    #[test]
    fn release_clears_the_held_slot_back_to_none() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let props = sample_held_properties();
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(props),
            )
            .unwrap();
        assert_eq!(individual.held_object(), Some(props));

        let result = individual.apply_grasp_release(
            ActionIntent {
                kind: ActionKind::Release,
            },
            &region,
            &MotorConfig::default(),
            None,
        );

        assert!(result.is_ok());
        assert_eq!(individual.held_object(), None);
    }

    #[test]
    fn grasping_with_nothing_actually_available_leaves_the_slot_unchanged() {
        // `Grasp` is still legal (the individual is alive), but
        // `available == None` means there was nothing adjacent to
        // actually pick up — the slot must not change.
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let props = sample_held_properties();
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(props),
            )
            .unwrap();

        let result = individual.apply_grasp_release(
            ActionIntent {
                kind: ActionKind::Grasp,
            },
            &region,
            &MotorConfig::default(),
            None,
        );

        assert!(result.is_ok());
        assert_eq!(
            individual.held_object(),
            Some(props),
            "nothing available to grasp must not clobber what was already held"
        );
    }

    /// The "no backdoor" property from SPEC-discovery-and-chronicle.md's
    /// Testing Strategy: `apply_grasp_release` must never populate or
    /// clear the held slot unless the underlying
    /// `motor::evaluate_action_with` call it makes internally actually
    /// returns `Ok`. A dead individual is this crate's one real,
    /// already-proven way to make that call fail (mirrors
    /// `motor`'s own `a_dead_individual_cannot_act_regardless_of_the_action_or_terrain`
    /// test) — exercised here across both `Grasp` and `Release`, with
    /// and without something available, to rule out every combination
    /// that could sneak a slot mutation through.
    #[test]
    fn a_dead_individual_s_grasp_or_release_never_touches_the_held_slot() {
        let region = generate_region(1, RegionId::new(0));
        let props = sample_held_properties();

        for (kind, available) in [
            (ActionKind::Grasp, Some(props)),
            (ActionKind::Grasp, None),
            (ActionKind::Release, Some(props)),
            (ActionKind::Release, None),
        ] {
            let mut individual = held_object_test_individual(false);
            assert_eq!(individual.held_object(), None);

            let result = individual.apply_grasp_release(
                ActionIntent { kind },
                &region,
                &MotorConfig::default(),
                available,
            );

            assert_eq!(result, Err(ActionError::IndividualIsDead));
            assert_eq!(
                individual.held_object(),
                None,
                "a dead individual's {kind:?} must never populate or otherwise touch the held slot"
            );
        }
    }

    /// Task D1.3's regression-proof requirement: `Manipulate` on a held
    /// object plus an adjacent one must produce the *exact* same value
    /// `materials::interactions::combine` already produces in
    /// isolation — proving `apply_manipulate` is a pass-through wire,
    /// not a reimplementation of the physics.
    #[test]
    fn manipulate_on_held_and_adjacent_objects_matches_materials_interactions_combine_exactly() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let held = sample_held_properties();
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(held),
            )
            .unwrap();

        let adjacent = materials::MaterialProperties::new(2.0, 1.5, 0.9, 0.3, -0.2, 0.4)
            .expect("fixed sample values are always valid");
        let expected = materials::interactions::combine(held, adjacent);

        let outcome = individual
            .apply_manipulate(
                ActionIntent {
                    kind: ActionKind::Manipulate,
                },
                &region,
                &MotorConfig::default(),
                Some(adjacent),
            )
            .unwrap();

        assert_eq!(outcome, ManipulateOutcome::Combined(expected));
        assert_eq!(individual.held_object(), Some(expected));
    }

    #[test]
    fn manipulate_with_nothing_held_produces_no_combination_and_leaves_the_slot_unchanged() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        assert_eq!(individual.held_object(), None);

        let adjacent = sample_held_properties();
        let outcome = individual
            .apply_manipulate(
                ActionIntent {
                    kind: ActionKind::Manipulate,
                },
                &region,
                &MotorConfig::default(),
                Some(adjacent),
            )
            .unwrap();

        assert_eq!(outcome, ManipulateOutcome::NoCombination);
        assert_eq!(individual.held_object(), None);
    }

    /// `Manipulate` with a held object and nothing adjacent to combine
    /// it with is `combine`'s counterpart case — `separate`'s real
    /// trigger (see [`SimIndividual::apply_manipulate`]'s doc comment).
    /// `sample_held_properties`'s mass (`1.0`) clears
    /// [`MINIMUM_SEPARATION_MASS`], so this must split via
    /// `materials::interactions::separate(held, SEPARATE_FRACTION)`
    /// exactly, not reimplement the math — same pass-through-wire proof
    /// `manipulate_on_held_and_adjacent_objects_matches_materials_interactions_combine_exactly`
    /// already holds `combine` to.
    #[test]
    fn manipulate_with_nothing_adjacent_and_a_qualifying_held_object_separates_it_into_two_real_halves(
    ) {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let held = sample_held_properties();
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(held),
            )
            .unwrap();

        let (expected_kept, expected_released) =
            materials::interactions::separate(held, SEPARATE_FRACTION)
                .expect("SEPARATE_FRACTION is a fixed constant in (0, 1)");

        let outcome = individual
            .apply_manipulate(
                ActionIntent {
                    kind: ActionKind::Manipulate,
                },
                &region,
                &MotorConfig::default(),
                None,
            )
            .unwrap();

        assert_eq!(
            outcome,
            ManipulateOutcome::Separated {
                kept: expected_kept,
                released: expected_released,
            }
        );
        assert_eq!(individual.held_object(), Some(expected_kept));
    }

    /// Below [`MINIMUM_SEPARATION_MASS`], `Manipulate` with nothing
    /// adjacent stays the pre-existing legal no-op — see
    /// [`MINIMUM_SEPARATION_MASS`]'s doc comment for why a floor exists
    /// at all.
    #[test]
    fn manipulate_with_nothing_adjacent_and_a_too_small_held_object_produces_no_combination_and_leaves_it_unchanged(
    ) {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let held = materials::MaterialProperties::new(
            MINIMUM_SEPARATION_MASS - 0.01,
            1.0,
            0.6,
            0.8,
            0.0,
            1.0,
        )
        .expect("fixed sample values are always valid");
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(held),
            )
            .unwrap();

        let outcome = individual
            .apply_manipulate(
                ActionIntent {
                    kind: ActionKind::Manipulate,
                },
                &region,
                &MotorConfig::default(),
                None,
            )
            .unwrap();

        assert_eq!(outcome, ManipulateOutcome::NoCombination);
        assert_eq!(individual.held_object(), Some(held));
    }

    #[test]
    fn a_dead_individual_s_manipulate_never_touches_the_held_slot_or_combines_anything() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(false);
        let adjacent = sample_held_properties();

        let result = individual.apply_manipulate(
            ActionIntent {
                kind: ActionKind::Manipulate,
            },
            &region,
            &MotorConfig::default(),
            Some(adjacent),
        );

        assert_eq!(result, Err(ActionError::IndividualIsDead));
        assert_eq!(individual.held_object(), None);
    }

    #[test]
    fn an_action_other_than_manipulate_never_combines_through_apply_manipulate() {
        let region = generate_region(1, RegionId::new(0));
        let mut individual = held_object_test_individual(true);
        let held = sample_held_properties();
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(held),
            )
            .unwrap();

        let adjacent = materials::MaterialProperties::new(2.0, 1.5, 0.9, 0.3, -0.2, 0.4)
            .expect("fixed sample values are always valid");

        for kind in [
            ActionKind::Rest,
            ActionKind::NoOp,
            ActionKind::Ingest,
            ActionKind::Grasp,
            ActionKind::Release,
        ] {
            let outcome = individual
                .apply_manipulate(ActionIntent { kind }, &region, &MotorConfig::default(), Some(adjacent))
                .unwrap();
            assert_eq!(outcome, ManipulateOutcome::NoCombination);
            assert_eq!(individual.held_object(), Some(held));
        }
    }

    #[test]
    fn an_action_other_than_grasp_or_release_never_touches_the_held_slot() {
        let region = generate_region(1, RegionId::new(0));
        let props = sample_held_properties();
        let mut individual = held_object_test_individual(true);
        individual
            .apply_grasp_release(
                ActionIntent {
                    kind: ActionKind::Grasp,
                },
                &region,
                &MotorConfig::default(),
                Some(props),
            )
            .unwrap();

        for kind in [
            ActionKind::Rest,
            ActionKind::NoOp,
            ActionKind::Ingest,
            ActionKind::Manipulate,
            ActionKind::Vocalise(0),
        ] {
            let result =
                individual.apply_grasp_release(ActionIntent { kind }, &region, &MotorConfig::default(), None);
            assert!(result.is_ok());
            assert_eq!(individual.held_object(), Some(props));
        }
    }

    /// A brain that always proposes the same fixed action, for
    /// exercising `advance_individual_one_tick`'s real
    /// `Grasp`/`Release`/`Manipulate` dispatch (`apply_tick_discovery`)
    /// deterministically.
    struct AlwaysAct(ActionKind);
    impl Brain for AlwaysAct {
        fn decide(&mut self, _observation: &Observation) -> ActionIntent {
            ActionIntent { kind: self.0 }
        }
        fn learn(&mut self, _experience: &Experience) {}
        fn snapshot(&self) -> brain_api::BrainSnapshot {
            brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            }
        }
    }

    fn discovery_test_individual(
        region_id: RegionId,
        brain_kind: ActionKind,
        held_object: Option<materials::MaterialProperties>,
        position: LocalPosition,
    ) -> SimIndividual {
        SimIndividual::new(
            IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(AlwaysAct(brain_kind)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            held_object,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        )
    }

    fn discovery_test_regions(region_id: RegionId, seed: u64) -> HashMap<RegionId, RegionRuntime> {
        let mut regions = HashMap::new();
        regions.insert(region_id, RegionRuntime::generate(seed, region_id));
        regions
    }

    /// A brain that records every real `Observation` it's handed
    /// (shared with the test via `Rc<RefCell<..>>`, since `Brain::decide`
    /// only gets `&mut self`, not any way back out to a caller) and
    /// always proposes the same fixed action — used to directly inspect
    /// what a real `advance_individual_one_tick` call actually built via
    /// `sense`, which `TickOutcome` itself never exposes.
    struct RecordingBrain {
        captured: Rc<RefCell<Option<Observation>>>,
        action: ActionKind,
    }
    impl Brain for RecordingBrain {
        fn decide(&mut self, observation: &Observation) -> ActionIntent {
            *self.captured.borrow_mut() = Some(*observation);
            ActionIntent { kind: self.action }
        }
        fn learn(&mut self, _experience: &Experience) {}
        fn snapshot(&self) -> brain_api::BrainSnapshot {
            brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            }
        }
    }

    /// Scans a bounded range of seeds for a real `RegionRuntime` where,
    /// around a real central passable tile, two real `ForagingGrid`
    /// patches within `FOOD_SENSING_RANGE` make
    /// `ecology::ForagingGrid::nearest_within_facing_bias`'s real boost
    /// flip *which concrete patch* wins depending on facing — the exact
    /// end-to-end scenario
    /// `rotating_toward_a_farther_patch_makes_it_the_sensed_forage_
    /// signal_through_the_real_tick_loop` needs, found the same "search
    /// a real range of seeds for the exact scenario this test needs"
    /// way `region_runtime_with_a_guaranteed_patch_of_kind` already
    /// does. Returns the real runtime, the origin, a direction whose
    /// real winner differs from `Direction::North`'s own (the default
    /// facing every freshly-constructed individual starts with), and
    /// both winners' real `(dx, dy)` offsets from `origin` for the test
    /// to compare against.
    fn region_runtime_with_a_real_facing_flip(
        region_id: RegionId,
        starting_seed: u64,
    ) -> (
        RegionRuntime,
        LocalPosition,
        Direction,
        (i64, i64),
        (i64, i64),
    ) {
        // Mirrors `ecology::foraging`'s own private
        // `FACING_SALIENCE_BOOST` — duplicated here only to compute the
        // real geometric condition a flip requires, the same "small
        // constant duplicated per real need" convention this project
        // already uses elsewhere (`cooking_splitmix64` vs.
        // `ecology::foraging`'s own private `splitmix64`).
        const MIRRORED_FACING_SALIENCE_BOOST: f32 = 0.85;
        let directions = [
            Direction::North,
            Direction::South,
            Direction::East,
            Direction::West,
        ];

        for seed in starting_seed..starting_seed + 3000 {
            let mut runtime = RegionRuntime::generate(seed, region_id);
            let origin = central_passable_tile(&runtime.map);
            // A patch at distance exactly 0 (the origin tile itself)
            // always wins outright regardless of facing (`dot == 0.0`
            // is never `> 0.0`, so it's never boosted, but distance
            // `0.0` is already the smallest possible rank) — skip any
            // seed where that's the case, since it can never produce a
            // facing-dependent flip.
            let (_, origin_kind) = runtime.food.consume_at_with_kind(origin.x, origin.y, 0.0);
            if origin_kind.is_some() {
                continue;
            }
            let range = FOOD_SENSING_RANGE as i64;
            let mut patches: Vec<(f32, i64, i64)> = Vec::new();
            for dy in -range..=range {
                for dx in -range..=range {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let x = origin.x as i64 + dx;
                    let y = origin.y as i64 + dy;
                    if x < 0 || y < 0 || x >= REGION_SIZE as i64 || y >= REGION_SIZE as i64 {
                        continue;
                    }
                    let (_, kind) = runtime.food.consume_at_with_kind(x as u32, y as u32, 0.0);
                    if kind.is_none() {
                        continue;
                    }
                    let distance = ((dx * dx + dy * dy) as f32).sqrt();
                    if distance <= FOOD_SENSING_RANGE as f32 {
                        patches.push((distance, dx, dy));
                    }
                }
            }
            if patches.len() < 2 {
                continue;
            }

            let winner_for = |direction: Direction| -> (i64, i64) {
                let (facing_dx, facing_dy) = direction.delta();
                let (facing_dx, facing_dy) = (facing_dx as f32, facing_dy as f32);
                let mut best: Option<(f32, i64, i64)> = None;
                for &(distance, dx, dy) in &patches {
                    let dot = dx as f32 * facing_dx + dy as f32 * facing_dy;
                    let rank = if dot > 0.0 {
                        distance * MIRRORED_FACING_SALIENCE_BOOST
                    } else {
                        distance
                    };
                    if best.is_none_or(|(best_rank, _, _)| rank < best_rank) {
                        best = Some((rank, dx, dy));
                    }
                }
                let (_, dx, dy) = best.expect("patches is non-empty, checked above");
                (dx, dy)
            };

            let default_winner = winner_for(Direction::North);
            for &direction in &directions {
                if direction == Direction::North {
                    continue;
                }
                let winner = winner_for(direction);
                if winner != default_winner {
                    return (
                        RegionRuntime::generate(seed, region_id),
                        origin,
                        direction,
                        default_winner,
                        winner,
                    );
                }
            }
        }
        panic!(
            "no seed in range produced a real facing-dependent forage-signal flip within \
             FOOD_SENSING_RANGE of a central passable tile — FACING_SALIENCE_BOOST or \
             ForagingConfig's placement_probability may have changed"
        );
    }

    /// Task D1's real-wiring requirement: `Grasp` through the live tick
    /// loop must populate the held slot from `RegionRuntime::raw_materials`'s
    /// real state, not a fabricated value, and must remove the object
    /// from the grid (GRASP consumes it from the environment entirely).
    #[test]
    fn advance_individual_one_tick_grasp_picks_up_a_real_object_from_region_raw_materials() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        let props = sample_held_properties();
        regions
            .get_mut(&region_id)
            .unwrap()
            .raw_materials
            .place_at(position.x, position.y, props);

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Grasp, None, position);

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), Some(props));
        assert_eq!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .raw_materials
                .take_at(position.x, position.y),
            None,
            "the object must be gone from the grid once grasped"
        );
    }

    #[test]
    fn advance_individual_one_tick_grasp_with_nothing_on_the_tile_leaves_held_slot_none() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        // Guarantee emptiness regardless of what generation placed.
        while regions
            .get_mut(&region_id)
            .unwrap()
            .raw_materials
            .take_at(position.x, position.y)
            .is_some()
        {}

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Grasp, None, position);

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), None);
    }

    /// `Release` must write the held object back into the real region
    /// state at the individual's current position — "released objects
    /// shouldn't just vanish."
    #[test]
    fn advance_individual_one_tick_release_writes_the_held_object_back_into_the_region() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        let props = sample_held_properties();

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Release, Some(props), position);

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), None);
        assert_eq!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .raw_materials
                .take_at(position.x, position.y),
            Some(props),
            "a released object must be placed back into the region's raw-material grid"
        );
    }

    /// Task D1.3-equivalent regression proof for the real tick loop:
    /// `Manipulate` dispatched through `advance_individual_one_tick`
    /// must combine the held object with a real object from
    /// `RegionRuntime::raw_materials` at the individual's own tile (the
    /// resolved `adjacent` source — see `apply_tick_discovery`'s doc
    /// comment), producing exactly what
    /// `materials::interactions::combine` already produces in
    /// isolation, and must consume that tile's object from the grid.
    #[test]
    fn advance_individual_one_tick_manipulate_combines_held_and_real_tile_object() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        let held = sample_held_properties();
        let on_tile = materials::MaterialProperties::new(2.0, 1.5, 0.9, 0.3, -0.2, 0.4)
            .expect("fixed sample values are always valid");
        regions
            .get_mut(&region_id)
            .unwrap()
            .raw_materials
            .place_at(position.x, position.y, on_tile);
        let expected = materials::interactions::combine(held, on_tile);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(held),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), Some(expected));
        assert_eq!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .raw_materials
                .take_at(position.x, position.y),
            None,
            "the combined-in tile object must be consumed from the grid, not left behind"
        );
        assert!(
            outcome.crafted_object,
            "a real Manipulate combine driven through the full tick loop must set \
             TickOutcome::crafted_object — the real trigger chronicle::Event::CraftedObject \
             detection needs"
        );
    }

    /// If `Manipulate` finds nothing held, the tile's object must be
    /// put back rather than silently disappearing from the world (the
    /// "lost and found" discipline `apply_tick_discovery` documents).
    #[test]
    fn advance_individual_one_tick_manipulate_with_nothing_held_returns_the_tile_object_to_the_grid()
    {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        let on_tile = sample_held_properties();
        regions
            .get_mut(&region_id)
            .unwrap()
            .raw_materials
            .place_at(position.x, position.y, on_tile);

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Manipulate, None, position);

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), None);
        assert_eq!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .raw_materials
                .take_at(position.x, position.y),
            Some(on_tile),
            "nothing was combined, so the tile's object must remain takeable afterward"
        );
        assert!(
            !outcome.crafted_object,
            "no combination happened, so TickOutcome::crafted_object must stay false"
        );
    }

    /// `separate`'s real-wiring counterpart to
    /// `advance_individual_one_tick_manipulate_combines_held_and_real_tile_object`:
    /// `Manipulate` dispatched through the full tick loop, with a real
    /// held object and nothing on the individual's own tile to combine
    /// it with, must split the held object via
    /// `materials::interactions::separate` — one half becomes the new
    /// `held_object`, the other half must be a real, independently
    /// takeable object in `RegionRuntime::raw_materials` at the
    /// individual's position (the same "lost and found" placement
    /// `place_at` already uses for `Release`).
    #[test]
    fn advance_individual_one_tick_manipulate_with_nothing_adjacent_separates_the_held_object_and_places_the_other_half_in_the_region()
    {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        // Guarantee nothing is already sitting on this tile to combine with.
        while regions
            .get_mut(&region_id)
            .unwrap()
            .raw_materials
            .take_at(position.x, position.y)
            .is_some()
        {}
        let held = sample_held_properties();
        let (expected_kept, expected_released) =
            materials::interactions::separate(held, SEPARATE_FRACTION)
                .expect("SEPARATE_FRACTION is a fixed constant in (0, 1)");

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(held),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(individual.held_object(), Some(expected_kept));
        assert_eq!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .raw_materials
                .take_at(position.x, position.y),
            Some(expected_released),
            "the other half of the split object must be a real, takeable object at the \
             individual's position"
        );
        assert!(
            !outcome.crafted_object,
            "a split is not a combine — TickOutcome::crafted_object must stay false"
        );
    }

    /// Searches a range of seeds for a real `RegionRuntime` (the exact
    /// shape `region-node` runs) whose `food` grid placed `kind` at
    /// some real tile, returning a fresh runtime plus that position.
    /// Used by Task D1.4's Checkpoint-D1-level tests, which exercise
    /// the tool-gated `Ingest` precondition through the full
    /// `advance_individual_one_tick` tick loop against real
    /// `RegionRuntime` state — not just `apply_tick_biology` in
    /// isolation — per the checkpoint's "demonstrated by real tests...
    /// against actual region-node state" bar.
    fn region_runtime_with_a_guaranteed_patch_of_kind(
        region_id: RegionId,
        starting_seed: u64,
        kind: ResourceKind,
    ) -> (RegionRuntime, LocalPosition) {
        for seed in starting_seed..starting_seed + 500 {
            let mut probe = RegionRuntime::generate(seed, region_id);
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE {
                    let (_, found) = probe.food.consume_at_with_kind(x, y, 0.0);
                    if found == Some(kind) {
                        let runtime = RegionRuntime::generate(seed, region_id);
                        return (runtime, LocalPosition { x, y });
                    }
                }
            }
        }
        panic!(
            "no seed in range placed a {kind:?} patch in a real RegionRuntime — \
             RegionRuntime::generate's defaults may have changed"
        );
    }

    /// Checkpoint D1's real bar for Success Criterion 2: no held
    /// object, real `AnimalBiomass` patch, real `RegionRuntime`, driven
    /// through the actual `advance_individual_one_tick` tick loop (the
    /// same function `region-node` calls) — must hard-fail end to end,
    /// not just when `apply_tick_biology` is called directly.
    #[test]
    fn advance_individual_one_tick_ingest_on_live_animal_biomass_without_a_qualifying_tool_hard_fails(
    ) {
        let region_id = RegionId::new(0);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ResourceKind::AnimalBiomass,
        );
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Ingest, None, position);
        individual.biology.adjust_hunger(0.5).unwrap();
        let before = individual.biology;

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            (individual.biology.hunger() - (before.hunger() + METABOLIC_HUNGER_PER_TICK)).abs()
                < 1e-6,
            "hunger must move only by passive drift when a real tick's hunt hard-fails for \
             lack of a qualifying tool: before={}, after={}",
            before.hunger(),
            individual.biology.hunger()
        );
        assert!(
            !outcome.tool_assisted_hunt_succeeded && !outcome.harvested,
            "a real, end-to-end hard-failed hunt must report neither a successful hunt nor a \
             harvest in TickOutcome"
        );
    }

    /// Mirror of the above: a qualifying held object, same real
    /// `RegionRuntime`-shaped `AnimalBiomass` patch, driven through the
    /// same real tick loop, must succeed — proving Success Criterion 2's
    /// positive path is also demonstrated end to end, not merely
    /// inferred from the hard-failure case.
    #[test]
    fn advance_individual_one_tick_ingest_on_live_animal_biomass_with_a_qualifying_tool_succeeds()
    {
        let region_id = RegionId::new(0);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ResourceKind::AnimalBiomass,
        );
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Ingest,
            Some(qualifying_held_object()),
            position,
        );
        individual.biology.adjust_hunger(0.5).unwrap();
        let before = individual.biology;

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            individual.biology.hunger() < before.hunger(),
            "a qualifying tool must let a real tick's hunt actually succeed"
        );
        assert!(
            outcome.tool_assisted_hunt_succeeded && outcome.harvested,
            "a real, end-to-end qualifying-tool hunt must report both \
             tool_assisted_hunt_succeeded and harvested in TickOutcome"
        );
        assert!(!outcome.scavenged_carrion);
    }

    // --- Real durability wear/breakage (previously-dormant
    // `materials::MaterialProperties::durability`) ---

    /// Task's real wear site (a) and its real consequence: a tool used
    /// repeatedly for hunting wears down and eventually breaks, after
    /// which the individual can no longer qualify for a hunt at all —
    /// proven end to end through the real `advance_individual_one_tick`
    /// tick loop against a real `RegionRuntime`, same bar the
    /// qualifying/non-qualifying tests above already meet, not just a
    /// direct call to `SimIndividual::wear_held_object`/
    /// `apply_tool_wear` in isolation.
    #[test]
    fn repeated_hunting_wears_down_and_eventually_breaks_the_tool_through_the_real_tick_loop() {
        let region_id = RegionId::new(0);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ResourceKind::AnimalBiomass,
        );
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        // Qualifies for hunting (sharpness/hardness comfortably over
        // both floors), but with only enough durability to survive a
        // couple of real tool-qualified hunts before TOOL_WEAR_PER_USE
        // breaks it.
        let fragile_tool = materials::MaterialProperties::new(1.0, 1.0, 0.8, 0.9, 0.0, 0.25)
            .expect("fixed sample values are always valid");
        assert!(qualifies_for_hunting(&fragile_tool));

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Ingest,
            Some(fragile_tool),
            position,
        );

        let mut successful_hunts = 0;
        for _ in 0..10 {
            if individual.held_object().is_none() {
                break;
            }
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                0,
            );
            if outcome.tool_assisted_hunt_succeeded {
                successful_hunts += 1;
            }
        }

        assert!(
            successful_hunts >= 2,
            "a fragile tool must survive at least its first couple of real qualifying hunts \
             before wear breaks it, got {successful_hunts}"
        );
        assert_eq!(
            individual.held_object(),
            None,
            "a tool worn past zero durability must be removed from held_object entirely, not \
             left behind at some non-positive durability value"
        );

        // The real, observable consequence: with no held object left,
        // the next attempt can no longer qualify for a live hunted
        // Ingest at all — the exact same hard-failure shape the
        // no-tool-at-all case already has.
        let before_hunger = individual.biology.hunger();
        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        assert!(
            !outcome.tool_assisted_hunt_succeeded,
            "once the tool has broken, there is nothing left for qualifies_for_hunting to check \
             and the hunt must hard-fail"
        );
        assert!(
            (individual.biology.hunger() - (before_hunger + METABOLIC_HUNGER_PER_TICK)).abs()
                < 1e-6,
            "a hard-failed hunt after the tool broke must move hunger only by passive drift"
        );
    }

    // --- Task T3.2: cooking's real mechanical effect ---

    /// The pure cook-or-burn roll must return the exact same answer for
    /// the exact same `(remaining_fuel, tick, position, individual_id)`
    /// inputs, every call — the "no flakiness" requirement this task's
    /// test plan calls for.
    #[test]
    fn food_burns_near_fire_is_deterministic_for_the_same_inputs() {
        let position = LocalPosition { x: 7, y: 3 };
        let first = food_burns_near_fire(0.1, 42, position, 9);
        let second = food_burns_near_fire(0.1, 42, position, 9);
        assert_eq!(first, second);
    }

    /// At or above `COOKING_LOW_FUEL_THRESHOLD`, burn probability is
    /// exactly `0.0` by construction — a fresh, well-fed fire must
    /// never burn food, regardless of tick/position/individual-id.
    /// Checked across a spread of real inputs, not just one.
    #[test]
    fn food_burns_near_fire_never_burns_with_a_fresh_well_fed_fire() {
        let position = LocalPosition { x: 1, y: 1 };
        for tick in 0..50u64 {
            assert!(
                !food_burns_near_fire(COOKING_LOW_FUEL_THRESHOLD, tick, position, tick),
                "a fire at exactly COOKING_LOW_FUEL_THRESHOLD must never burn food, tick={tick}"
            );
            assert!(
                !food_burns_near_fire(1.0, tick, position, tick),
                "a fully-fed fire must never burn food, tick={tick}"
            );
        }
    }

    /// A nearly-spent fire (`remaining_fuel` close to `0.0`, near
    /// `COOKING_MAX_BURN_PROBABILITY`) must actually burn food on at
    /// least one real tick within a bounded search range — proves the
    /// burn branch is reachable, not merely theoretically nonzero. Same
    /// "search a range of real inputs for the scenario this test needs"
    /// pattern `grid_with_a_guaranteed_patch_of_kind` already uses
    /// elsewhere in this module.
    #[test]
    fn food_burns_near_fire_can_actually_burn_with_a_nearly_spent_fire() {
        let position = LocalPosition { x: 2, y: 9 };
        let burned = (0..200u64).any(|tick| food_burns_near_fire(0.001, tick, position, 1));
        assert!(
            burned,
            "a nearly-spent fire must burn food for at least one tick in a 0..200 search range"
        );
    }

    /// Same real tick/position/individual-id must always produce the
    /// same cooked-or-burnt outcome end to end through
    /// `apply_tick_biology` (not just the pure helper in isolation) —
    /// two otherwise-identical calls against identically-seeded,
    /// freshly-generated state must agree exactly, including the
    /// resulting energy value.
    #[test]
    fn apply_tick_biology_cook_or_burn_outcome_is_deterministic_across_repeated_identical_calls() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(1, region_id);
        let (mut food_a, position_a) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Fruit);
        let (mut food_b, position_b) =
            grid_with_a_guaranteed_patch_of_kind(&region_map, 1, ResourceKind::Fruit);
        assert_eq!(position_a, position_b);

        let mut bio_a = BiologicalState::founder(Sex::Female);
        let mut bio_b = BiologicalState::founder(Sex::Female);

        let outcome_a = apply_tick_biology(
            &mut bio_a,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position_a,
            &mut food_a,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            Some(0.05),
            17,
            3,
        );
        let outcome_b = apply_tick_biology(
            &mut bio_b,
            100_000.0,
            ActionIntent {
                kind: ActionKind::Ingest,
            },
            position_b,
            &mut food_b,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            0.0,
            Some(0.05),
            17,
            3,
        );

        assert_eq!(outcome_a.cooked, outcome_b.cooked);
        assert_eq!(outcome_a.burnt, outcome_b.burnt);
        assert_eq!(
            bio_a.energy(),
            bio_b.energy(),
            "identical real tick/position/individual-id inputs must produce bit-identical \
             resulting energy, not just an agreeing cooked/burnt flag"
        );
    }

    /// Task T3.2's cook-bonus half, proven end to end: a real `Ingest`
    /// next to a real, fresh lit fire (`remaining_fuel` at the real
    /// `WOOD_FUEL_PER_IGNITION` starting amount, comfortably above
    /// `COOKING_LOW_FUEL_THRESHOLD` so `food_burns_near_fire`'s
    /// probability is exactly `0.0` — this test isolates the cook
    /// bonus, not the burn roll, which has its own dedicated test
    /// below) restores strictly more energy than the identical `Ingest`
    /// with no fire nearby at all — driven through the real
    /// `advance_individual_one_tick` tick loop against a real
    /// `RegionRuntime`, not `apply_tick_biology` in isolation.
    #[test]
    fn advance_individual_one_tick_a_cooked_ingest_near_a_fresh_fire_restores_more_energy_than_the_same_ingest_with_no_fire_nearby(
    ) {
        let region_id = RegionId::new(0);

        let (mut runtime_with_fire, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Fruit);
        assert!(
            runtime_with_fire
                .fire
                .ignite_at(position.x, position.y, WOOD_FUEL_PER_IGNITION),
            "a tile with no prior fire must accept a fresh ignition"
        );
        let mut regions_with_fire = HashMap::new();
        regions_with_fire.insert(region_id, runtime_with_fire);
        let mut individual_with_fire =
            discovery_test_individual(region_id, ActionKind::Ingest, None, position);
        individual_with_fire.biology.adjust_energy(-0.5).unwrap();
        let before_with_fire = individual_with_fire.biology.energy();

        let outcome_with_fire = advance_individual_one_tick(
            &mut individual_with_fire,
            &mut regions_with_fire,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        let gain_with_fire = individual_with_fire.biology.energy() - before_with_fire;

        let (runtime_without_fire, position_without_fire) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Fruit);
        assert_eq!(
            position_without_fire, position,
            "the same starting_seed search must find the same real patch both times"
        );
        let mut regions_without_fire = HashMap::new();
        regions_without_fire.insert(region_id, runtime_without_fire);
        let mut individual_without_fire =
            discovery_test_individual(region_id, ActionKind::Ingest, None, position_without_fire);
        individual_without_fire.biology.adjust_energy(-0.5).unwrap();
        let before_without_fire = individual_without_fire.biology.energy();

        let outcome_without_fire = advance_individual_one_tick(
            &mut individual_without_fire,
            &mut regions_without_fire,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        let gain_without_fire = individual_without_fire.biology.energy() - before_without_fire;

        assert!(
            outcome_with_fire.cooked,
            "a real Ingest next to a fresh lit fire must be reported as cooked"
        );
        assert!(!outcome_with_fire.burnt, "a fresh fire must never report burnt");
        assert!(
            !outcome_without_fire.cooked && !outcome_without_fire.burnt,
            "with no fire nearby, neither flag must fire"
        );
        assert!(
            gain_with_fire > gain_without_fire,
            "a cooked Ingest must restore strictly more energy than the same Ingest with no \
             fire nearby: with_fire={gain_with_fire}, without_fire={gain_without_fire}"
        );
    }

    /// Task T3.2's two-sided requirement: a real `Ingest` near a real
    /// lit fire can also produce a *worse* outcome than no fire at all,
    /// under the right real fire-state conditions (a nearly-spent fire,
    /// low `remaining_fuel`) — not merely a guaranteed bonus. Driven end
    /// to end through `advance_individual_one_tick` against a real
    /// `RegionRuntime`, searching a bounded range of real ticks for one
    /// whose deterministic roll actually burns — same search-for-a-
    /// real-scenario pattern as
    /// `food_burns_near_fire_can_actually_burn_with_a_nearly_spent_fire`,
    /// just end to end this time.
    #[test]
    fn advance_individual_one_tick_a_burnt_ingest_near_a_nearly_spent_fire_restores_less_energy_than_the_same_ingest_with_no_fire_nearby(
    ) {
        let region_id = RegionId::new(0);

        let (baseline_runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Fruit);
        let mut baseline_regions = HashMap::new();
        baseline_regions.insert(region_id, baseline_runtime);
        let mut baseline_individual =
            discovery_test_individual(region_id, ActionKind::Ingest, None, position);
        baseline_individual.biology.adjust_energy(-0.5).unwrap();
        let baseline_before = baseline_individual.biology.energy();
        advance_individual_one_tick(
            &mut baseline_individual,
            &mut baseline_regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        let baseline_gain = baseline_individual.biology.energy() - baseline_before;

        let mut found_burnt = false;
        for tick in 0..200u64 {
            let (mut runtime, burn_position) =
                region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Fruit);
            assert_eq!(burn_position, position);
            assert!(runtime.fire.ignite_at(burn_position.x, burn_position.y, 0.001));
            let mut regions = HashMap::new();
            regions.insert(region_id, runtime);
            let mut individual =
                discovery_test_individual(region_id, ActionKind::Ingest, None, burn_position);
            individual.biology.adjust_energy(-0.5).unwrap();
            let before = individual.biology.energy();

            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );

            if outcome.burnt {
                let gain = individual.biology.energy() - before;
                assert!(
                    gain < baseline_gain,
                    "a burnt Ingest must restore strictly less energy than the same Ingest \
                     with no fire nearby: burnt={gain}, baseline={baseline_gain}"
                );
                assert!(!outcome.cooked, "burnt and cooked must be mutually exclusive");
                found_burnt = true;
                break;
            }
        }

        assert!(
            found_burnt,
            "a nearly-spent fire must produce at least one real burnt Ingest within a 0..200 \
             tick search range"
        );
    }

    // --- Task T1.3: live thermal drift + consequences wiring ---

    /// Searches a range of seeds for a real generated tile matching
    /// `predicate`, returning that seed and the tile's local position —
    /// same "search a range of seeds for a real generated instance of
    /// what this test needs" pattern
    /// `grid_with_a_guaranteed_patch_of_kind` already uses for a
    /// specific `ResourceKind`, applied here to `geography::Tile`
    /// fields instead (Task T1.3's tests need specific real
    /// terrain/ambient-temperature combinations, not a synthetic
    /// fixture).
    fn seed_with_a_tile_matching(
        starting_seed: u64,
        region_id: RegionId,
        predicate: impl Fn(&geography::Tile) -> bool,
    ) -> (u64, LocalPosition) {
        for seed in starting_seed..starting_seed + 300 {
            let region = generate_region(seed, region_id);
            for y in 0..REGION_SIZE {
                for x in 0..REGION_SIZE {
                    if predicate(region.tile_at(x, y)) {
                        return (seed, LocalPosition { x, y });
                    }
                }
            }
        }
        panic!("no seed in range produced a tile matching the predicate");
    }

    /// Runs `advance_individual_one_tick` for up to `ticks` ticks on a
    /// stationary (always-`NoOp`) real individual at a fixed real
    /// position in a `RegionRuntime` generated from `seed`, returning
    /// the biology after the loop (or after an early death). Stationary
    /// is essential here: any `Move` could carry the individual off the
    /// specific terrain tile the test picked via
    /// [`seed_with_a_tile_matching`]. Asserts `temperature` never
    /// leaves its valid range at any point along the way (the same
    /// bounded-vital property `biology::thermal`'s own unit tests
    /// already prove in isolation — this proves it holds through the
    /// real tick loop too).
    fn run_stationary_individual(
        region_id: RegionId,
        seed: u64,
        position: LocalPosition,
        ticks: u64,
    ) -> BiologicalState {
        let mut regions = discovery_test_regions(region_id, seed);
        let mut individual = discovery_test_individual(region_id, ActionKind::NoOp, None, position);
        for tick in 0..ticks {
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
            assert!(
                (0.0..=1.0).contains(&individual.biology.temperature()),
                "temperature left its valid range at tick {tick}"
            );
            if !outcome.alive {
                break;
            }
        }
        individual.biology
    }

    /// Acceptance criterion 1 (`tasks/todo-thermal-and-shelter.md` Task
    /// T1.3): a real individual on harsh `Ice` terrain with no fire
    /// nearby drifts toward a cold ambient and eventually takes real
    /// thermal damage, proven against a real `RegionRuntime`/
    /// `advance_individual_one_tick` — not a synthetic fixture.
    #[test]
    fn a_real_individual_on_ice_terrain_with_no_fire_drifts_cold_and_eventually_takes_thermal_damage(
    ) {
        let region_id = RegionId::new(0);
        let (seed, position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Ice && tile.temperature < 0.1
        });

        // 200 ticks is comfortably inside the window where passive
        // hunger/energy drift ALONE cannot yet cause any
        // `apply_metabolic_consequences` damage (hunger reaches only
        // 0.002*200 = 0.4, strictly below `MetabolicConfig::default()`'s
        // 0.5 starvation onset; energy only falls to 0.8, nowhere near
        // its 0.3 exhaustion onset) — so any health loss observed here
        // is attributable to cold, not starvation/exhaustion. Checked
        // directly below via the `hunger()` assertion, not just assumed.
        let biology = run_stationary_individual(region_id, seed, position, 200);

        assert!(
            biology.hunger() <= 0.5,
            "test window must stay inside the no-starvation-damage zone so health loss is \
             attributable to cold, hunger was {}",
            biology.hunger()
        );
        assert!(
            biology.temperature() < 0.5,
            "body temperature must have drifted down toward a real cold ambient on Ice \
             terrain, got {}",
            biology.temperature()
        );
        assert!(
            biology.health() < 1.0,
            "sustained real cold exposure on Ice terrain with no fire nearby must \
             eventually cause measurable thermal damage via a real RegionRuntime/\
             advance_individual_one_tick run, got health {}",
            biology.health()
        );
    }

    /// Acceptance criterion 2: a real individual on well-buffered
    /// terrain drifts more slowly than one on exposed terrain.
    ///
    /// Confirms `TerrainType::thermal_buffer_coefficient`'s documented
    /// direction ("lower = more buffered/sheltering, i.e. slower
    /// drift") actually produces slower drift once wired through
    /// `apply_tick_biology`'s real formula — not merely assumed from
    /// the coefficient's doc comment. Both tiles are real, generated
    /// terrain on the cold side of the ideal midpoint (`0.5`): Ice's
    /// ambient gap from `0.5` is forced to `> 0.4` (`temperature < 0.1`,
    /// and `Ice` itself requires `< 0.15`); Forest's is forced to be
    /// `<= 0.35` but `> 0.15` (`temperature < 0.35`, and `Forest`
    /// itself requires `>= 0.15`). Even in the least favorable
    /// combination (Ice's gap at its ~0.4 minimum, Forest's at its
    /// ~0.35 maximum — only a ~1.14x difference in Ice's favor), the
    /// terrains' thermal_buffer_coefficient difference (Ice `0.9` vs.
    /// Forest `0.15`, a 6x difference) dominates: a direct calculation
    /// from this crate's exact drift formula puts Ice's displacement
    /// after 30 ticks at roughly 4-12x Forest's across the whole range
    /// the predicates below allow, so a real measured difference here
    /// is attributable to the coefficient, not a lucky choice of
    /// ambient magnitude.
    #[test]
    fn a_real_individual_on_better_buffered_forest_terrain_drifts_more_slowly_than_on_ice() {
        let region_id = RegionId::new(0);
        let (ice_seed, ice_position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Ice && tile.temperature < 0.1
        });
        let (forest_seed, forest_position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Forest && tile.temperature < 0.35
        });

        let ticks = 30;
        let ice_biology = run_stationary_individual(region_id, ice_seed, ice_position, ticks);
        let forest_biology =
            run_stationary_individual(region_id, forest_seed, forest_position, ticks);

        let ice_drift = (ice_biology.temperature() - 0.5).abs();
        let forest_drift = (forest_biology.temperature() - 0.5).abs();

        assert!(ice_drift > 0.0, "the Ice individual must have drifted at all");
        assert!(
            forest_drift < ice_drift,
            "well-buffered Forest terrain must drift more slowly than exposed Ice terrain \
             over the same number of real ticks: forest drifted {forest_drift}, ice drifted \
             {ice_drift}"
        );
    }

    // --- Task T2.3: fire ignition via Manipulate + fire's thermal effect ---

    #[test]
    fn qualifies_for_fire_starting_reuses_qualifies_for_hunting_exactly() {
        assert!(qualifies_for_fire_starting(&qualifying_held_object()));
        assert!(!qualifies_for_fire_starting(&plain_rock_held_object()));
    }

    /// Acceptance criterion 1 (`tasks/todo-thermal-and-shelter.md` Task
    /// T2.3): a real individual can ignite a fire via `Grasp`+
    /// `Manipulate` on real `Wood` — here, the `Grasp` half is modeled
    /// by the individual already holding a qualifying tool (the same
    /// "acquire a tool elsewhere, bring it here" shape Task D1.4's
    /// tool-gated hunting already established — see
    /// `qualifies_for_fire_starting`'s doc comment), and `Manipulate` is
    /// driven through the real `advance_individual_one_tick` tick loop
    /// against a real, generated `RegionRuntime` whose `food` grid
    /// genuinely placed a `Wood` patch — not a synthetic fixture.
    #[test]
    fn advance_individual_one_tick_manipulate_with_a_qualifying_tool_on_a_real_wood_patch_ignites_a_real_fire(
    ) {
        let region_id = RegionId::new(0);
        let (runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Wood);
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(qualifying_held_object()),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            outcome.fire_ignited,
            "a real Manipulate with a qualifying held tool on a real Wood patch must ignite a \
             fire"
        );
        // Acceptance criterion 2's "resulting FireGrid entry is real and
        // queryable" — checked directly against the real region state
        // this tick actually mutated, not inferred from the outcome flag
        // alone.
        let fire_fuel = regions
            .get(&region_id)
            .unwrap()
            .fire
            .remaining_fuel_at(position.x, position.y);
        assert!(
            matches!(fire_fuel, Some(fuel) if fuel > 0.0),
            "the ignited fire must be a real, queryable FireGrid entry with positive remaining \
             fuel, got {fire_fuel:?}"
        );
    }

    /// Negative mirror: a held object that fails
    /// `qualifies_for_fire_starting` must never ignite a fire, even
    /// standing on the exact same real Wood patch — proving the gate
    /// checks the held object's actual properties, same discipline
    /// `ingest_on_live_fish_with_a_non_qualifying_held_object_is_still_a_hard_failure`
    /// already uses for the hunting-tool gate.
    #[test]
    fn advance_individual_one_tick_manipulate_without_a_qualifying_tool_on_a_real_wood_patch_does_not_ignite_fire(
    ) {
        let region_id = RegionId::new(0);
        let (mut runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Wood);
        // Guarantee no raw-material object also sits here: otherwise
        // `Manipulate`'s existing combine step could combine the
        // non-qualifying held object with an adjacent one and
        // accidentally produce a qualifying result, which would make
        // this test about combine's own sharpness-max behavior instead
        // of the fire-starting gate it's meant to isolate.
        while runtime.raw_materials.take_at(position.x, position.y).is_some() {}
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(plain_rock_held_object()),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            !outcome.fire_ignited,
            "a non-qualifying held object must never ignite a fire, even on a real Wood patch"
        );
        assert_eq!(
            regions
                .get(&region_id)
                .unwrap()
                .fire
                .remaining_fuel_at(position.x, position.y),
            None,
            "no real FireGrid entry must exist after a disqualified ignition attempt"
        );
    }

    /// A qualifying tool with nothing to burn (no real Wood at this
    /// tile) must also be a legal no-op — the tile itself is the real
    /// fuel source (see `qualifies_for_fire_starting`'s doc comment), so
    /// no amount of tool quality substitutes for it.
    #[test]
    fn advance_individual_one_tick_manipulate_with_a_qualifying_tool_but_no_real_wood_does_not_ignite_fire(
    ) {
        let region_id = RegionId::new(0);
        let mut runtime = RegionRuntime::generate(1, region_id);
        let position = (0..REGION_SIZE)
            .flat_map(|y| (0..REGION_SIZE).map(move |x| (x, y)))
            .map(|(x, y)| LocalPosition { x, y })
            .find(|p| {
                let (_, kind) = runtime.food.consume_at_with_kind(p.x, p.y, 0.0);
                kind != Some(ResourceKind::Wood)
            })
            .expect("a real region must have at least one tile with no real Wood patch");
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(qualifying_held_object()),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert!(
            !outcome.fire_ignited,
            "a qualifying tool with no real Wood underfoot must never ignite a fire"
        );
    }

    /// Confirms ignition's fuel is real, consumed Wood — not a
    /// fabricated constant the patch never actually paid.
    #[test]
    fn igniting_a_fire_consumes_real_wood_from_the_patch() {
        let region_id = RegionId::new(0);
        let (mut runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Wood);
        while runtime.raw_materials.take_at(position.x, position.y).is_some() {}
        let before = runtime
            .food
            .nearest_within(position.x, position.y, 0)
            .expect("a real Wood patch must be found here")
            .abundance_fraction;
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(qualifying_held_object()),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        assert!(outcome.fire_ignited);

        let after = regions
            .get(&region_id)
            .unwrap()
            .food
            .nearest_within(position.x, position.y, 0)
            .map(|signal| signal.abundance_fraction)
            .unwrap_or(0.0);
        assert!(
            after < before,
            "igniting a fire must consume real Wood from the real patch: before={before}, \
             after={after}"
        );
    }

    /// Task's real wear site (b): a real ignition must actually reduce
    /// the held fire-starting tool's durability by `TOOL_WEAR_PER_USE`
    /// — the second real wear-consuming consequence, proven end to end
    /// alongside the hunting one above.
    #[test]
    fn igniting_a_fire_wears_the_held_tools_durability() {
        let region_id = RegionId::new(0);
        let (runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Wood);
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let held = qualifying_held_object();
        let mut individual =
            discovery_test_individual(region_id, ActionKind::Manipulate, Some(held), position);

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        assert!(outcome.fire_ignited);

        let after = individual
            .held_object()
            .expect("held.durability (1.0) comfortably survives one real wear application");
        assert!(
            (after.durability - (held.durability - TOOL_WEAR_PER_USE)).abs() < 1e-6,
            "a real ignition must wear the held tool's durability down by exactly \
             TOOL_WEAR_PER_USE: before={}, after={}",
            held.durability,
            after.durability
        );
    }

    /// A tool worn down to exactly `TOOL_WEAR_PER_USE` of durability is
    /// destroyed outright by one more real ignition, not left behind at
    /// some non-positive value — see
    /// `SimIndividual::wear_held_object`'s doc comment for why
    /// destruction, not `RawMaterialGrid::place_at`, is the chosen
    /// consequence.
    #[test]
    fn igniting_a_fire_with_a_nearly_spent_tool_breaks_it_entirely() {
        let region_id = RegionId::new(0);
        let (runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ResourceKind::Wood);
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let nearly_spent =
            materials::MaterialProperties::new(1.0, 1.0, 0.8, 0.9, 0.0, TOOL_WEAR_PER_USE)
                .expect("fixed sample values are always valid");
        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Manipulate,
            Some(nearly_spent),
            position,
        );

        let outcome = advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        assert!(outcome.fire_ignited);
        assert_eq!(
            individual.held_object(),
            None,
            "a tool worn to exactly 0.0 durability must be removed from held_object entirely"
        );
    }

    // --- motor::ActionKind::Rotate's real consequence (previously
    // indistinguishable from NoOp) ---

    /// A fresh `SimIndividual` must start at the documented default
    /// facing, and a real `Rotate` through the real tick loop must
    /// change it to exactly the direction chosen — a real, immediate,
    /// deterministic state change, checkable directly on
    /// `SimIndividual` state after a real tick.
    #[test]
    fn a_real_rotate_through_the_tick_loop_sets_facing_to_the_chosen_direction() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Rotate(Direction::East), None, position);
        assert_eq!(
            individual.facing(),
            Direction::North,
            "a freshly-constructed individual must start at the documented default facing"
        );

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(
            individual.facing(),
            Direction::East,
            "a real Rotate(East) through the real tick loop must set facing to East"
        );
    }

    /// Every action other than `Rotate` must leave `facing` exactly as
    /// it was — the same "untouched unless this specific action says
    /// otherwise" shape `held_object` already has for every action
    /// besides `Grasp`/`Release`/`Manipulate`.
    #[test]
    fn an_action_other_than_rotate_never_touches_facing() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);

        let mut individual =
            discovery_test_individual(region_id, ActionKind::Rest, None, position);

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );

        assert_eq!(
            individual.facing(),
            Direction::North,
            "a real Rest must never change facing away from its default"
        );
    }

    /// `Rotate`'s one real *behavioral* consequence beyond the bare
    /// state change itself: rotating to face a real, farther patch
    /// makes that patch — not the real, unbiased nearest one — the
    /// forage signal a real subsequent tick actually senses, proven
    /// end to end through the real `advance_individual_one_tick` tick
    /// loop against a real, generated `RegionRuntime`, not just a
    /// direct call to `ecology::ForagingGrid::nearest_within_facing_bias`
    /// in isolation (that function's own dedicated tests already cover
    /// the pure ranking logic).
    #[test]
    fn rotating_toward_a_farther_patch_makes_it_the_sensed_forage_signal_through_the_real_tick_loop(
    ) {
        let region_id = RegionId::new(0);
        let (runtime, origin, flip_direction, default_winner, flipped_winner) =
            region_runtime_with_a_real_facing_flip(region_id, 1);
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);

        let mut individual = discovery_test_individual(
            region_id,
            ActionKind::Rotate(flip_direction),
            None,
            origin,
        );

        // Tick 0: sensing still uses the default facing (North) — this
        // tick's real Rotate only takes effect for every *subsequent*
        // tick's sensing, per `facing`'s own field doc.
        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            0,
        );
        assert_eq!(individual.facing(), flip_direction);

        // Swap in a brain that records the real Observation it's
        // handed, so tick 1's real `sense()` call — which now uses the
        // facing this individual just rotated to — is directly
        // inspectable (`TickOutcome` itself never exposes it).
        let captured: Rc<RefCell<Option<Observation>>> = Rc::new(RefCell::new(None));
        individual.brain = Box::new(RecordingBrain {
            captured: captured.clone(),
            action: ActionKind::NoOp,
        });

        advance_individual_one_tick(
            &mut individual,
            &mut regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            1,
        );

        let observation = captured
            .borrow()
            .expect("RecordingBrain must have captured a real Observation on tick 1");
        let (expected_dx, expected_dy) = flipped_winner;
        let expected_distance =
            ((expected_dx * expected_dx + expected_dy * expected_dy) as f32).sqrt();
        let (expected_direction_x, expected_direction_y) = (
            expected_dx as f32 / expected_distance,
            expected_dy as f32 / expected_distance,
        );
        let visual = observation.visual();
        assert!(
            (visual[0] - expected_direction_x).abs() < 1e-4
                && (visual[1] - expected_direction_y).abs() < 1e-4,
            "after rotating to face {flip_direction:?}, the real sensed forage signal must point \
             toward the real patch the facing bias favors {flipped_winner:?} (direction \
             ({expected_direction_x}, {expected_direction_y})), not the unbiased default winner \
             {default_winner:?}: got visual=({}, {})",
            visual[0],
            visual[1]
        );
    }

    /// Acceptance criterion 2 (Checkpoint T2 / Success Criterion 5): a
    /// real individual standing near a real, lit fire experiences
    /// measurably reduced thermal drift/damage compared to the same
    /// individual with no fire nearby, proven end to end against real
    /// `RegionRuntime`/`advance_individual_one_tick` state. The fire
    /// here is ignited directly via `FireGrid::ignite_at` rather than
    /// through a real `Manipulate` call — this test's job is isolating
    /// the *thermal* half of T2.3 (fire's `effective_ambient_near`
    /// override reaching the real drift formula), which is independent
    /// of how the fire came to exist; the ignition-trigger tests above
    /// already prove the `Manipulate` half end to end.
    #[test]
    fn a_real_individual_near_a_lit_fire_drifts_less_cold_than_one_with_no_fire_nearby() {
        let region_id = RegionId::new(0);
        let (seed, position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Ice && tile.temperature < 0.1
        });
        let ticks = 150;

        let no_fire_biology = run_stationary_individual(region_id, seed, position, ticks);

        let mut regions = discovery_test_regions(region_id, seed);
        assert!(
            regions
                .get_mut(&region_id)
                .unwrap()
                .fire
                .ignite_at(position.x, position.y, 5.0),
            "test setup: igniting a fresh fire at a previously-unlit real tile must succeed"
        );
        let mut individual = discovery_test_individual(region_id, ActionKind::NoOp, None, position);
        for tick in 0..ticks {
            advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
        }
        let with_fire_biology = individual.biology;

        let no_fire_drift = (no_fire_biology.temperature() - 0.5).abs();
        let with_fire_drift = (with_fire_biology.temperature() - 0.5).abs();
        assert!(
            with_fire_drift < no_fire_drift,
            "a real individual near a real lit fire must drift less from the ideal midpoint \
             (0.5) than the same individual with no fire nearby: no_fire_drift={no_fire_drift}, \
             with_fire_drift={with_fire_drift}"
        );
        assert!(
            with_fire_biology.health() >= no_fire_biology.health(),
            "reduced cold drift near a real fire must translate into no worse (and in this \
             window, measurably better) real thermal health than with no fire nearby: \
             no_fire_health={}, with_fire_health={}",
            no_fire_biology.health(),
            with_fire_biology.health()
        );
    }

    // --- Real gap-closing task: `Strike`/`PhysicalInteraction` world-side
    // consequences, end to end through `advance_individual_one_tick` +
    // `apply_tick_social_interactions` — not a hand-rolled duplicate of
    // `social::inflict_injury`/`social::transfer_resources`'s own already-
    // tested logic (`crates/social/src/interaction.rs`'s test module
    // proves those functions correct in isolation; these tests prove the
    // live tick loop actually calls them). ---

    fn social_test_individual(
        id: u64,
        region_id: RegionId,
        position: LocalPosition,
        brain_kind: ActionKind,
        strength: f32,
    ) -> SimIndividual {
        SimIndividual::new(
            IndividualId::new(id),
            region_id,
            position,
            biology::Traits::new(strength, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(AlwaysAct(brain_kind)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        )
    }

    /// Same as [`social_test_individual`], but with an explicit
    /// `held_object` — for tests that need a real object in hand (e.g.
    /// a dense `Strike` weapon) rather than empty hands.
    fn social_test_individual_with_held_object(
        id: u64,
        region_id: RegionId,
        position: LocalPosition,
        brain_kind: ActionKind,
        strength: f32,
        held_object: Option<materials::MaterialProperties>,
    ) -> SimIndividual {
        SimIndividual::new(
            IndividualId::new(id),
            region_id,
            position,
            biology::Traits::new(strength, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(AlwaysAct(brain_kind)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            held_object,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        )
    }

    /// A compact, concentrated-mass object clearing
    /// `MINIMUM_STRIKE_WEAPON_DENSITY` (`density == 2.0`, comfortably
    /// above the `1.6` threshold) — the "compact rock" fixture for
    /// dense-weapon `Strike` tests.
    fn dense_strike_weapon() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 0.5, 0.8, 0.3, -0.4, 0.8)
            .expect("fixed sample values are always valid")
    }

    /// A held object of the same mass as [`dense_strike_weapon`] but
    /// large for that mass (`density == 1.0`, below
    /// `MINIMUM_STRIKE_WEAPON_DENSITY`) — the "big piece of wood"
    /// fixture demonstrating that holding *something* is not on its own
    /// enough to trigger the dense-weapon bonus.
    fn light_strike_object() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 1.0, 0.3, 0.1, 0.4, 0.5)
            .expect("fixed sample values are always valid")
    }

    /// Drives `individual` through one real `advance_individual_one_tick`
    /// call (so its `last_action` is set the real way, not poked
    /// directly) against a freshly-generated single-region map.
    fn advance_one_social_test_tick(
        individual: &mut SimIndividual,
        regions: &mut HashMap<RegionId, RegionRuntime>,
        tick: u64,
    ) {
        advance_individual_one_tick(
            individual,
            regions,
            &WorldTopology::flat_six_region_grid(),
            &BoundaryConfig::default(),
            &MetabolicConfig::default(),
            tick,
        );
    }

    #[test]
    fn strike_injury_amount_increases_monotonically_with_striker_strength() {
        let weak = strike_injury_amount(0.0);
        let strong = strike_injury_amount(1.0);
        assert!(weak > 0.0, "even a strength-0.0 strike must do real damage");
        assert!(strong > weak, "a stronger striker must inflict more injury");
        assert_eq!(weak, BASE_STRIKE_INJURY_AMOUNT);
        assert_eq!(
            strong,
            BASE_STRIKE_INJURY_AMOUNT + STRIKE_INJURY_STRENGTH_SCALE
        );
    }

    #[test]
    fn strike_damage_multiplier_requires_both_a_held_object_and_sufficient_density() {
        assert_eq!(
            strike_damage_multiplier(None),
            1.0,
            "no held object must be the unchanged unarmed baseline"
        );
        assert_eq!(
            strike_damage_multiplier(Some(&light_strike_object())),
            1.0,
            "a held object below MINIMUM_STRIKE_WEAPON_DENSITY must not get the bonus"
        );
        assert_eq!(
            strike_damage_multiplier(Some(&dense_strike_weapon())),
            DENSE_WEAPON_STRIKE_MULTIPLIER,
            "a held object at/above MINIMUM_STRIKE_WEAPON_DENSITY must get the full bonus"
        );
    }

    #[test]
    fn strike_against_a_living_adjacent_target_through_the_real_tick_loop_inflicts_real_injury_and_records_both_histories(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let striker_position = LocalPosition { x: 5, y: 5 };
        let target_position = LocalPosition { x: 6, y: 5 };

        let mut striker = social_test_individual(
            1,
            region_id,
            striker_position,
            ActionKind::Strike(Direction::East),
            1.0,
        );
        let mut target =
            social_test_individual(2, region_id, target_position, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut striker, &mut regions, 1);
        advance_one_social_test_tick(&mut target, &mut regions, 1);
        let target_health_before = target.biology.health();

        let mut individuals = vec![striker, target];
        apply_tick_social_interactions(&mut individuals, 1);

        let expected_amount = strike_injury_amount(1.0);
        assert!(
            (individuals[1].biology.health() - (target_health_before - expected_amount)).abs()
                < 1e-6,
            "target's health must drop by exactly the real inflict_injury amount"
        );
        assert_eq!(individuals[0].interaction_history().len(), 1);
        assert_eq!(individuals[1].interaction_history().len(), 1);
        let striker_id = individuals[0].id;
        let target_id = individuals[1].id;
        assert_eq!(
            individuals[0].interaction_history().records()[0],
            social::InteractionRecord {
                other: target_id,
                kind: InteractionKind::Injury { amount: expected_amount },
                tick: 1,
            }
        );
        assert_eq!(
            individuals[1].interaction_history().records()[0],
            social::InteractionRecord {
                other: striker_id,
                kind: InteractionKind::Injury { amount: expected_amount },
                tick: 1,
            }
        );
    }

    #[test]
    fn a_strike_with_a_dense_held_weapon_inflicts_measurably_more_damage_than_the_same_strike_unarmed(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let striker_position = LocalPosition { x: 5, y: 5 };
        let target_position = LocalPosition { x: 6, y: 5 };

        // Unarmed baseline, through a real tick.
        let mut unarmed_striker = social_test_individual(
            1,
            region_id,
            striker_position,
            ActionKind::Strike(Direction::East),
            1.0,
        );
        let mut unarmed_target =
            social_test_individual(2, region_id, target_position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut unarmed_striker, &mut regions, 1);
        advance_one_social_test_tick(&mut unarmed_target, &mut regions, 1);
        let unarmed_health_before = unarmed_target.biology.health();
        let mut unarmed_individuals = vec![unarmed_striker, unarmed_target];
        apply_tick_social_interactions(&mut unarmed_individuals, 1);
        let unarmed_damage = unarmed_health_before - unarmed_individuals[1].biology.health();

        // Same strike, same striker strength, but holding a real dense
        // weapon this time — through a fresh real tick on fresh regions.
        let mut regions = discovery_test_regions(region_id, 11);
        let mut armed_striker = social_test_individual_with_held_object(
            1,
            region_id,
            striker_position,
            ActionKind::Strike(Direction::East),
            1.0,
            Some(dense_strike_weapon()),
        );
        let mut armed_target =
            social_test_individual(2, region_id, target_position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut armed_striker, &mut regions, 1);
        advance_one_social_test_tick(&mut armed_target, &mut regions, 1);
        let armed_health_before = armed_target.biology.health();
        let mut armed_individuals = vec![armed_striker, armed_target];
        apply_tick_social_interactions(&mut armed_individuals, 1);
        let armed_damage = armed_health_before - armed_individuals[1].biology.health();

        assert!(
            armed_damage > unarmed_damage,
            "a dense held weapon must inflict measurably more damage than the same strike \
             unarmed: armed={armed_damage}, unarmed={unarmed_damage}"
        );
        let expected_armed_damage = strike_injury_amount(1.0) * DENSE_WEAPON_STRIKE_MULTIPLIER;
        assert!(
            (armed_damage - expected_armed_damage).abs() < 1e-6,
            "armed damage must be exactly the multiplier-scaled amount"
        );
    }

    #[test]
    fn strike_with_no_living_target_on_the_adjacent_tile_is_a_legal_noop() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let striker_position = LocalPosition { x: 5, y: 5 };

        let mut striker = social_test_individual(
            1,
            region_id,
            striker_position,
            ActionKind::Strike(Direction::East),
            1.0,
        );
        advance_one_social_test_tick(&mut striker, &mut regions, 1);
        let health_before = striker.biology.health();

        let mut individuals = vec![striker];
        apply_tick_social_interactions(&mut individuals, 1);

        assert_eq!(individuals[0].biology.health(), health_before);
        assert!(individuals[0].interaction_history().is_empty());
    }

    #[test]
    fn strike_against_a_dead_target_does_not_record_or_double_kill() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let striker_position = LocalPosition { x: 5, y: 5 };
        let target_position = LocalPosition { x: 6, y: 5 };

        let mut striker = social_test_individual(
            1,
            region_id,
            striker_position,
            ActionKind::Strike(Direction::East),
            1.0,
        );
        let mut target =
            social_test_individual(2, region_id, target_position, ActionKind::Rest, 0.5);
        target
            .biology
            .adjust_health(-1.0)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        assert!(!target.biology.is_alive());

        advance_one_social_test_tick(&mut striker, &mut regions, 1);

        let mut individuals = vec![striker, target];
        apply_tick_social_interactions(&mut individuals, 1);

        assert!(
            individuals[0].interaction_history().is_empty(),
            "a dead target is not a real target"
        );
        assert!(individuals[1].interaction_history().is_empty());
    }

    #[test]
    fn mutual_physical_interaction_between_adjacent_individuals_transfers_real_resources_and_records_both_histories(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position_a = LocalPosition { x: 5, y: 5 };
        let position_b = LocalPosition { x: 6, y: 5 };

        let mut a = social_test_individual(
            1,
            region_id,
            position_a,
            ActionKind::PhysicalInteraction,
            0.5,
        );
        a.biology
            .adjust_carried_resources(10.0)
            .expect("adjusting a living founder's carried resources always succeeds");
        let mut b = social_test_individual(
            2,
            region_id,
            position_b,
            ActionKind::PhysicalInteraction,
            0.5,
        );

        advance_one_social_test_tick(&mut a, &mut regions, 1);
        advance_one_social_test_tick(&mut b, &mut regions, 1);

        let mut individuals = vec![a, b];
        apply_tick_social_interactions(&mut individuals, 1);

        assert_eq!(individuals[0].biology.carried_resources(), 5.0);
        assert_eq!(individuals[1].biology.carried_resources(), 5.0);
        assert_eq!(individuals[0].interaction_history().len(), 1);
        assert_eq!(individuals[1].interaction_history().len(), 1);
        assert_eq!(
            individuals[0].interaction_history().records()[0].kind,
            InteractionKind::ResourceTransfer { amount: 5.0 }
        );
        assert_eq!(
            individuals[1].interaction_history().records()[0].kind,
            InteractionKind::ResourceTransfer { amount: 5.0 }
        );
    }

    #[test]
    fn a_one_sided_physical_interaction_produces_no_transfer() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position_a = LocalPosition { x: 5, y: 5 };
        let position_b = LocalPosition { x: 6, y: 5 };

        let mut a = social_test_individual(
            1,
            region_id,
            position_a,
            ActionKind::PhysicalInteraction,
            0.5,
        );
        a.biology
            .adjust_carried_resources(10.0)
            .expect("adjusting a living founder's carried resources always succeeds");
        // `b` chooses `Rest`, not `PhysicalInteraction` — only one side
        // asserting contact must never be enough on its own.
        let mut b = social_test_individual(2, region_id, position_b, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut a, &mut regions, 1);
        advance_one_social_test_tick(&mut b, &mut regions, 1);

        let mut individuals = vec![a, b];
        apply_tick_social_interactions(&mut individuals, 1);

        assert_eq!(individuals[0].biology.carried_resources(), 10.0);
        assert_eq!(individuals[1].biology.carried_resources(), 0.0);
        assert!(individuals[0].interaction_history().is_empty());
        assert!(individuals[1].interaction_history().is_empty());
    }

    #[test]
    fn mutual_physical_interaction_with_tied_carried_resources_is_a_legal_noop() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position_a = LocalPosition { x: 5, y: 5 };
        let position_b = LocalPosition { x: 6, y: 5 };

        // Both start at the founder default (`carried_resources() ==
        // 0.0`) — the common "neither is carrying anything" tie.
        let mut a = social_test_individual(
            1,
            region_id,
            position_a,
            ActionKind::PhysicalInteraction,
            0.5,
        );
        let mut b = social_test_individual(
            2,
            region_id,
            position_b,
            ActionKind::PhysicalInteraction,
            0.5,
        );

        advance_one_social_test_tick(&mut a, &mut regions, 1);
        advance_one_social_test_tick(&mut b, &mut regions, 1);

        let mut individuals = vec![a, b];
        apply_tick_social_interactions(&mut individuals, 1);

        assert_eq!(individuals[0].biology.carried_resources(), 0.0);
        assert_eq!(individuals[1].biology.carried_resources(), 0.0);
        assert!(individuals[0].interaction_history().is_empty());
        assert!(individuals[1].interaction_history().is_empty());
    }

    #[test]
    fn mutual_physical_interaction_requires_real_adjacency_not_just_matching_intent() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position_a = LocalPosition { x: 5, y: 5 };
        // Far enough away to fail `are_adjacent` (Chebyshev distance > 1).
        let position_b = LocalPosition { x: 20, y: 20 };

        let mut a = social_test_individual(
            1,
            region_id,
            position_a,
            ActionKind::PhysicalInteraction,
            0.5,
        );
        a.biology
            .adjust_carried_resources(10.0)
            .expect("adjusting a living founder's carried resources always succeeds");
        let mut b = social_test_individual(
            2,
            region_id,
            position_b,
            ActionKind::PhysicalInteraction,
            0.5,
        );

        advance_one_social_test_tick(&mut a, &mut regions, 1);
        advance_one_social_test_tick(&mut b, &mut regions, 1);

        let mut individuals = vec![a, b];
        apply_tick_social_interactions(&mut individuals, 1);

        assert_eq!(individuals[0].biology.carried_resources(), 10.0);
        assert_eq!(individuals[1].biology.carried_resources(), 0.0);
        assert!(individuals[0].interaction_history().is_empty());
        assert!(individuals[1].interaction_history().is_empty());
    }

    // --- Real gap-closing task: `Vocalise`'s world-side consequence,
    // end to end through `advance_individual_one_tick` +
    // `apply_tick_communication` — same "prove the live tick loop
    // actually calls the already-tested crate, not a hand-rolled
    // duplicate" discipline as the `Strike`/`PhysicalInteraction` tests
    // above. ---

    #[test]
    fn a_real_vocalise_produces_a_signal_an_adjacent_listener_perceives_and_learns_the_real_outcome_from(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let speaker_position = LocalPosition { x: 5, y: 5 };
        let listener_position = LocalPosition { x: 6, y: 5 };

        let mut speaker =
            social_test_individual(1, region_id, speaker_position, ActionKind::Vocalise(3), 0.5);
        let mut listener =
            social_test_individual(2, region_id, listener_position, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut speaker, &mut regions, 1);
        advance_one_social_test_tick(&mut listener, &mut regions, 1);
        let listener_reward = listener.last_reward;

        let mut individuals = vec![speaker, listener];
        let repertoire = communication::SignalRepertoire::default_size();
        let propagation_config = communication::PropagationConfig::default();
        apply_tick_communication(&mut individuals, &repertoire, &propagation_config, 1);

        let signature = repertoire
            .signature_for(communication::SignalId(3))
            .unwrap();
        assert_eq!(
            individuals[1].associative_memory().predict(&signature),
            Some(listener_reward),
            "the listener must learn a real association between the perceived signal and its \
             own real biological outcome this tick"
        );
        assert_eq!(
            individuals[0].associative_memory().predict(&signature),
            None,
            "a speaker never perceives — let alone learns from — its own vocalisation"
        );
    }

    #[test]
    fn a_vocalise_beyond_propagation_range_teaches_the_listener_nothing() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let speaker_position = LocalPosition { x: 5, y: 5 };
        // Chebyshev/Euclidean distance 55 tiles — well beyond
        // `PropagationConfig::default().max_range` (20.0).
        let listener_position = LocalPosition { x: 60, y: 5 };

        let mut speaker =
            social_test_individual(1, region_id, speaker_position, ActionKind::Vocalise(3), 0.5);
        let mut listener =
            social_test_individual(2, region_id, listener_position, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut speaker, &mut regions, 1);
        advance_one_social_test_tick(&mut listener, &mut regions, 1);

        let mut individuals = vec![speaker, listener];
        let repertoire = communication::SignalRepertoire::default_size();
        let propagation_config = communication::PropagationConfig::default();
        apply_tick_communication(&mut individuals, &repertoire, &propagation_config, 1);

        assert!(
            individuals[1].associative_memory().is_empty(),
            "a signal beyond propagation range must teach the listener nothing at all"
        );
    }

    #[test]
    fn a_dead_listener_learns_nothing_and_a_dead_speaker_produces_no_signal() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let speaker_position = LocalPosition { x: 5, y: 5 };
        let listener_position = LocalPosition { x: 6, y: 5 };

        let mut speaker =
            social_test_individual(1, region_id, speaker_position, ActionKind::Vocalise(3), 0.5);
        let mut listener =
            social_test_individual(2, region_id, listener_position, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut speaker, &mut regions, 1);
        advance_one_social_test_tick(&mut listener, &mut regions, 1);
        listener
            .biology
            .adjust_health(-1.0)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        assert!(!listener.biology.is_alive());

        let mut individuals = vec![speaker, listener];
        let repertoire = communication::SignalRepertoire::default_size();
        let propagation_config = communication::PropagationConfig::default();
        apply_tick_communication(&mut individuals, &repertoire, &propagation_config, 1);

        assert!(
            individuals[1].associative_memory().is_empty(),
            "a dead listener cannot perceive or learn from anything"
        );

        // Mirror case: a dead speaker's `Vocalise` (chosen before it
        // died, or simply never re-evaluated) must never produce a real
        // signal for anyone else to perceive.
        let living_listener_position = LocalPosition { x: 6, y: 5 };
        let mut dead_speaker =
            social_test_individual(3, region_id, speaker_position, ActionKind::Vocalise(3), 0.5);
        let mut living_listener = social_test_individual(
            4,
            region_id,
            living_listener_position,
            ActionKind::Rest,
            0.5,
        );
        advance_one_social_test_tick(&mut dead_speaker, &mut regions, 1);
        advance_one_social_test_tick(&mut living_listener, &mut regions, 1);
        dead_speaker
            .biology
            .adjust_health(-1.0)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        assert!(!dead_speaker.biology.is_alive());

        let mut individuals2 = vec![dead_speaker, living_listener];
        apply_tick_communication(&mut individuals2, &repertoire, &propagation_config, 1);

        assert!(
            individuals2[1].associative_memory().is_empty(),
            "a dead speaker's stale Vocalise must never produce a real signal"
        );
    }

    #[test]
    fn repeated_consistent_exposure_to_the_same_signal_and_outcome_climbs_in_strength() {
        let region_id = RegionId::new(0);
        let speaker_position = LocalPosition { x: 5, y: 5 };
        let listener_position = LocalPosition { x: 6, y: 5 };
        let repertoire = communication::SignalRepertoire::default_size();
        let propagation_config = communication::PropagationConfig::default();
        let signature = repertoire
            .signature_for(communication::SignalId(3))
            .unwrap();

        let speaker =
            social_test_individual(1, region_id, speaker_position, ActionKind::Vocalise(3), 0.5);
        let listener =
            social_test_individual(2, region_id, listener_position, ActionKind::Rest, 0.5);
        let mut individuals = vec![speaker, listener];
        let mut regions = discovery_test_regions(region_id, 11);

        let mut strengths = Vec::new();
        for tick in 1..=5u64 {
            for individual in &mut individuals {
                advance_one_social_test_tick(individual, &mut regions, tick);
            }
            apply_tick_communication(&mut individuals, &repertoire, &propagation_config, tick);
            strengths.push(individuals[1].associative_memory().strength_for(&signature));
        }

        // Every real tick here applies the exact same passive-drift-only
        // outcome (no `Ingest`, no `Strike`) to the listener, so the
        // recorded reward is consistent across repetitions — strength
        // should climb, exactly like `memory::AssociativeMemory`'s own
        // `strength_climbs_with_repeated_consistent_reinforcement` test
        // proves for the underlying mechanism in isolation.
        assert!(
            strengths.iter().all(Option::is_some),
            "every tick perceived the same in-range signal: {strengths:?}"
        );
        let first = strengths.first().unwrap().unwrap();
        let last = strengths.last().unwrap().unwrap();
        assert!(
            last > first,
            "repeated consistent exposure must climb in strength: {strengths:?}"
        );
    }

    // --- leader_boosted_reward ---

    #[test]
    fn leader_boosted_reward_leaves_a_non_leaders_reward_unchanged() {
        assert_eq!(leader_boosted_reward(0.02, false), 0.02);
        assert_eq!(leader_boosted_reward(-0.02, false), -0.02);
    }

    #[test]
    fn leader_boosted_reward_scales_a_leaders_reward_by_the_documented_bonus() {
        assert_eq!(leader_boosted_reward(0.02, true), 0.02 * LEADER_IMITATION_BONUS);
    }

    #[test]
    fn leader_boosted_reward_can_cross_the_salience_threshold_a_plain_reward_alone_would_not() {
        // A real reward magnitude that, on its own, falls short of
        // `MINIMUM_SALIENT_IMITATION_REWARD` — this is the exact case
        // the leader bonus exists to change the outcome of, chosen
        // deliberately rather than asserted as a tautology of the
        // formula.
        let raw_reward: f32 = 0.008;
        assert!(
            raw_reward.abs() < MINIMUM_SALIENT_IMITATION_REWARD,
            "this test needs a genuinely below-threshold raw reward to mean anything"
        );
        assert!(
            leader_boosted_reward(raw_reward, false).abs() < MINIMUM_SALIENT_IMITATION_REWARD,
            "without leader status, this reward must still fall short"
        );
        assert!(
            leader_boosted_reward(raw_reward, true).abs() >= MINIMUM_SALIENT_IMITATION_REWARD,
            "with leader status, the real bonus must push this exact reward over the threshold"
        );
    }

    // --- apply_tick_imitation ---

    /// Adjacent-tile offset from `patch_position`, computed so the
    /// result always stays within the region regardless of which edge
    /// `region_runtime_with_a_guaranteed_patch_of_kind`'s scan happened
    /// to land on (that scan starts from `(0, 0)`, so an `x == 0`
    /// result is common).
    fn adjacent_within_bounds(patch_position: LocalPosition) -> LocalPosition {
        if patch_position.x > 0 {
            LocalPosition {
                x: patch_position.x - 1,
                y: patch_position.y,
            }
        } else {
            LocalPosition {
                x: patch_position.x + 1,
                y: patch_position.y,
            }
        }
    }

    #[test]
    fn apply_tick_imitation_lets_a_nearby_observer_genuinely_learn_from_a_real_demonstrators_rewarded_action(
    ) {
        let region_id = RegionId::new(0);
        let (region_runtime, patch_position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 20, ResourceKind::Vegetation);
        let observer_position = adjacent_within_bounds(patch_position);
        let mut regions = HashMap::new();
        regions.insert(region_id, region_runtime);

        // The demonstrator: a fixed-action brain that always `Ingest`s,
        // standing on a real, guaranteed gathered-kind patch — a
        // gathered kind needs no held tool, so this real `Ingest`
        // succeeds and genuinely restores hunger/energy (same real
        // mechanism `ingest_at_a_real_food_patch_restores_both_hunger_
        // and_energy` already proves in isolation).
        let mut demonstrator =
            social_test_individual(1, region_id, patch_position, ActionKind::Ingest, 0.5);
        // A fresh founder starts already satiated/energetic, which would
        // leave `Ingest` with nothing real to restore (clamped at the
        // ceiling, zero delta, zero reward) — same deficit
        // `ingest_at_a_real_food_patch_restores_both_hunger_and_energy`
        // already sets up for the identical reason.
        demonstrator
            .biology
            .adjust_hunger(0.5)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        demonstrator
            .biology
            .adjust_energy(-0.5)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        // The observer: a real `TabularBrain`, so this test can prove
        // genuine learning against its actual Q-table, not a synthetic
        // fixture brain.
        let observer_seed = 77;
        let tabular_config = brain_tabular::TabularConfig::default();
        let mut observer = SimIndividual::new(
            IndividualId::new(2),
            region_id,
            observer_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(brain_tabular::TabularBrain::new(
                observer_seed,
                tabular_config.clone(),
            )),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );

        advance_one_social_test_tick(&mut demonstrator, &mut regions, 1);
        advance_one_social_test_tick(&mut observer, &mut regions, 1);

        let demonstrator_reward = demonstrator.last_reward;
        assert!(
            demonstrator_reward > 0.0,
            "a real Ingest on a guaranteed gathered-kind patch must produce a real positive \
             reward for this test to mean anything: got {demonstrator_reward}"
        );
        let context = observer
            .pending
            .as_ref()
            .expect("the observer is alive after its own tick, so pending must be Some")
            .observation;
        let before_q = brain_tabular::TabularBrain::from_snapshot(
            &observer.brain.snapshot(),
            observer_seed,
            tabular_config.clone(),
        )
        .expect("a freshly-taken snapshot must always restore")
        .q_value(&context, ActionKind::Ingest);
        assert_eq!(before_q, 0.0, "an untrained Q-table starts at exactly zero");

        let mut individuals = vec![demonstrator, observer];
        let imitated = apply_tick_imitation(&mut individuals, 1, None);

        // This pass is symmetric across the whole population — every
        // living individual with a real `last_action` is simultaneously
        // a demonstrator to everyone nearby *and* an observer of
        // everyone nearby — but [`MINIMUM_SALIENT_IMITATION_REWARD`]
        // gates which of those real observations are actually salient
        // enough to imitate. The observer's own real action this tick
        // (`TabularBrain::decide`'s own choice, at a fresh, all-zero
        // Q-table) nets only ordinary passive-drift-sized reward, below
        // that threshold, so the demonstrator never finds the observer
        // salient enough to imitate back; only the observer's real,
        // clearly-salient observation of the demonstrator's rewarded
        // `Ingest` fires.
        assert_eq!(
            imitated,
            vec![IndividualId::new(1)],
            "the observer must have imitated exactly the one real, salient, adjacent demonstration"
        );
        let after_q = brain_tabular::TabularBrain::from_snapshot(
            &individuals[1].brain.snapshot(),
            observer_seed,
            tabular_config,
        )
        .expect("snapshot must always restore")
        .q_value(&context, ActionKind::Ingest);
        assert!(
            after_q > before_q,
            "observing a real, positively-rewarded Ingest must measurably increase the \
             observer's own learned Q-value for Ingest in that context: before={before_q}, \
             after={after_q}"
        );
    }

    #[test]
    fn apply_tick_imitation_never_lets_an_individual_observe_itself() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = LocalPosition { x: 5, y: 5 };
        let mut individual =
            social_test_individual(1, region_id, position, ActionKind::Ingest, 0.5);
        advance_one_social_test_tick(&mut individual, &mut regions, 1);
        let snapshot_before = individual.brain.snapshot();

        let mut individuals = vec![individual];
        let imitated = apply_tick_imitation(&mut individuals, 1, None);

        assert!(
            imitated.is_empty(),
            "a lone individual has no other demonstrator to observe, including itself"
        );
        assert_eq!(
            individuals[0].brain.snapshot().payload,
            snapshot_before.payload,
            "an individual's own action/reward must never feed back into its own brain as \
             an imitated observation"
        );
    }

    #[test]
    fn apply_tick_imitation_never_observes_a_non_adjacent_individual() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let demonstrator_position = LocalPosition { x: 5, y: 5 };
        // Chebyshev distance well beyond 1 — same out-of-range distance
        // `a_vocalise_beyond_propagation_range_teaches_the_listener_
        // nothing` already uses for its own adjacency-independent
        // out-of-range case.
        let observer_position = LocalPosition { x: 60, y: 5 };

        let mut demonstrator = social_test_individual(
            1,
            region_id,
            demonstrator_position,
            ActionKind::Ingest,
            0.5,
        );
        let mut observer =
            social_test_individual(2, region_id, observer_position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut demonstrator, &mut regions, 1);
        advance_one_social_test_tick(&mut observer, &mut regions, 1);
        let snapshot_before = observer.brain.snapshot();

        let mut individuals = vec![demonstrator, observer];
        let imitated = apply_tick_imitation(&mut individuals, 1, None);

        assert!(
            imitated.is_empty(),
            "a non-adjacent individual's action must never be observed"
        );
        assert_eq!(
            individuals[1].brain.snapshot().payload,
            snapshot_before.payload,
            "a non-adjacent demonstrator must never affect the observer's brain"
        );
    }

    #[test]
    fn apply_tick_imitation_does_not_observe_a_demonstrator_who_took_no_action_this_tick() {
        // A dead individual's `last_action` is always `None` (reset on
        // death — see `last_action`'s own field doc), which already
        // exercises "no real action to observe" via the same liveness
        // gate every other population-wide pass in this file uses.
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let demonstrator_position = LocalPosition { x: 5, y: 5 };
        let observer_position = LocalPosition { x: 6, y: 5 };

        let mut demonstrator = social_test_individual(
            1,
            region_id,
            demonstrator_position,
            ActionKind::Ingest,
            0.5,
        );
        let mut observer =
            social_test_individual(2, region_id, observer_position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut demonstrator, &mut regions, 1);
        advance_one_social_test_tick(&mut observer, &mut regions, 1);
        demonstrator
            .biology
            .adjust_health(-1.0)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        assert!(!demonstrator.biology.is_alive());

        let mut individuals = vec![demonstrator, observer];
        let imitated = apply_tick_imitation(&mut individuals, 1, None);

        assert!(
            imitated.is_empty(),
            "a dead demonstrator's stale last_action must never be observed"
        );
    }

    #[test]
    fn apply_tick_imitation_does_not_imitate_a_demonstrator_whose_reward_is_below_the_salience_threshold(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let demonstrator_position = LocalPosition { x: 5, y: 5 };
        let observer_position = LocalPosition { x: 6, y: 5 };

        // `Rest` produces only ordinary passive metabolic drift this
        // tick — no real `Ingest`/`Strike`/other consequence — so its
        // real reward magnitude stays well under
        // `MINIMUM_SALIENT_IMITATION_REWARD`.
        let mut demonstrator =
            social_test_individual(1, region_id, demonstrator_position, ActionKind::Rest, 0.5);
        let mut observer =
            social_test_individual(2, region_id, observer_position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut demonstrator, &mut regions, 1);
        advance_one_social_test_tick(&mut observer, &mut regions, 1);
        assert!(
            demonstrator.last_reward.abs() < MINIMUM_SALIENT_IMITATION_REWARD,
            "this test needs a real, below-threshold reward to mean anything: got {}",
            demonstrator.last_reward
        );

        let mut individuals = vec![demonstrator, observer];
        let imitated = apply_tick_imitation(&mut individuals, 1, None);

        assert!(
            imitated.is_empty(),
            "a demonstrator whose only real outcome this tick was ordinary passive drift must \
             not be imitated"
        );
    }

    #[test]
    fn apply_tick_imitation_enforces_a_per_observer_cooldown_between_consecutive_imitation_events()
    {
        let region_id = RegionId::new(0);
        let (region_runtime, patch_position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 30, ResourceKind::Vegetation);
        let observer_position = adjacent_within_bounds(patch_position);
        let mut regions = HashMap::new();
        regions.insert(region_id, region_runtime);

        let mut demonstrator =
            social_test_individual(1, region_id, patch_position, ActionKind::Ingest, 0.5);
        demonstrator
            .biology
            .adjust_hunger(0.5)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        demonstrator
            .biology
            .adjust_energy(-0.5)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        let mut observer =
            social_test_individual(2, region_id, observer_position, ActionKind::Rest, 0.5);

        advance_one_social_test_tick(&mut demonstrator, &mut regions, 1);
        advance_one_social_test_tick(&mut observer, &mut regions, 1);
        assert!(
            demonstrator.last_reward.abs() >= MINIMUM_SALIENT_IMITATION_REWARD,
            "this test needs a real, salient reward to mean anything: got {}",
            demonstrator.last_reward
        );

        let mut individuals = vec![demonstrator, observer];
        let demonstrator_id = IndividualId::new(1);

        let first = apply_tick_imitation(&mut individuals, 1, None);
        assert_eq!(
            first,
            vec![demonstrator_id],
            "the first real, salient, adjacent demonstration must be imitated"
        );

        let still_cooling_down =
            apply_tick_imitation(&mut individuals, 1 + IMITATION_COOLDOWN_TICKS - 1, None);
        assert!(
            still_cooling_down.is_empty(),
            "an observer still within its own cooldown window must not imitate again, even \
             though the same salient demonstrator is still real, adjacent, and acting"
        );

        let after_cooldown = apply_tick_imitation(&mut individuals, 1 + IMITATION_COOLDOWN_TICKS, None);
        assert_eq!(
            after_cooldown,
            vec![demonstrator_id],
            "once the cooldown has fully elapsed, the observer must be eligible to imitate again"
        );
    }

    // --- Task N1.1: pure day/night function
    // (SPEC-nature-predators-and-nightfall.md) ---

    /// Acceptance criterion: "is_night(tick)/time_of_day_fraction(tick)
    /// is deterministic — same tick always produces the same result."
    /// Same shape as the cooking mechanism's own
    /// `food_burns_near_fire_is_deterministic_for_the_same_inputs` test
    /// — `is_night`/`time_of_day_fraction` are pure functions of `tick`
    /// alone, so repeated calls with the same input can never disagree,
    /// but this is the test that makes that acceptance criterion a real,
    /// checked fact rather than an unverified claim.
    #[test]
    fn is_night_and_time_of_day_fraction_are_deterministic_for_the_same_tick() {
        for tick in [0u64, 1, 47, 48, 95, 96, 143, 144, 1_000, 999_999] {
            assert_eq!(is_night(tick), is_night(tick), "tick={tick}");
            assert_eq!(
                time_of_day_fraction(tick),
                time_of_day_fraction(tick),
                "tick={tick}"
            );
        }
    }

    /// Acceptance criterion: "A full DAILY_TICKS-length window contains
    /// both day and night." Checked starting from an arbitrary,
    /// deliberately-not-cycle-aligned tick (`37`) so this isn't
    /// trivially true only because the window happens to start exactly
    /// at a day/night boundary.
    #[test]
    fn a_full_day_length_window_contains_both_day_and_night() {
        let start = 37u64;
        let mut saw_night = false;
        let mut saw_day = false;
        for offset in 0..DAY_LENGTH_TICKS {
            if is_night(start + offset) {
                saw_night = true;
            } else {
                saw_day = true;
            }
        }
        assert!(
            saw_night,
            "a full DAY_LENGTH_TICKS window must contain at least one night tick"
        );
        assert!(
            saw_day,
            "a full DAY_LENGTH_TICKS window must contain at least one day tick"
        );
    }

    /// Pins down the exact chosen night window (the first
    /// `NIGHT_LENGTH_TICKS` ticks of each `DAY_LENGTH_TICKS`-tick cycle)
    /// at its boundaries, including the first tick of a second cycle —
    /// not just "some night and some day exist somewhere."
    #[test]
    fn is_night_matches_the_chosen_night_window_at_cycle_boundaries() {
        assert!(is_night(0), "tick 0 is the start of the first night");
        assert!(
            is_night(NIGHT_LENGTH_TICKS - 1),
            "the last tick of the night window is still night"
        );
        assert!(
            !is_night(NIGHT_LENGTH_TICKS),
            "the first tick after the night window has ended is day"
        );
        assert!(
            !is_night(DAY_LENGTH_TICKS - 1),
            "the last tick of the day cycle is still day"
        );
        assert!(
            is_night(DAY_LENGTH_TICKS),
            "the first tick of the next cycle is night again"
        );
    }

    /// `time_of_day_fraction` must stay within its documented
    /// `0.0..1.0` range for arbitrary ticks, including ticks spanning
    /// multiple full cycles.
    #[test]
    fn time_of_day_fraction_is_bounded_in_zero_to_one() {
        for tick in [0u64, 1, 72, 143, 144, 1_000, 999_999] {
            let fraction = time_of_day_fraction(tick);
            assert!(
                (0.0..1.0).contains(&fraction),
                "fraction={fraction} out of bounds for tick={tick}"
            );
        }
    }

    /// `simulation-core`'s locally-duplicated [`DAY_LENGTH_TICKS`] must
    /// never silently drift out of sync with
    /// `chronicle::digest::DAILY_TICKS` (re-exported at the crate root
    /// as `chronicle::DAILY_TICKS`, since `chronicle`'s `digest` module
    /// is private) — the newspaper's own day-length convention this
    /// constant is deliberately kept consistent with. `chronicle` is a
    /// `[dev-dependencies]`-only crate for exactly this cross-check (see
    /// `Cargo.toml`); it is not part of this crate's production
    /// dependency graph.
    #[test]
    fn day_length_ticks_matches_chronicles_daily_ticks() {
        assert_eq!(DAY_LENGTH_TICKS, chronicle::DAILY_TICKS);
    }

    // --- Task N2.1/N2.2: predator attacks + shelter's second purpose ---

    /// Acceptance criterion: "A real individual with a real adjacent
    /// predator at night takes real injury, proven against real
    /// `RegionRuntime`/`advance_individual_one_tick`." Forces a real
    /// predator spawn by overwriting the region's default (low-
    /// probability) `PredatorConfig` with an always-spawns one — since
    /// `PredatorGrid::advance_all` places a freshly-spawned predator at
    /// exactly a living individual's position (see that function's own
    /// doc comment), driving a single real night tick with this
    /// individual as the only living individual guarantees a real,
    /// co-located predator, no synthetic fixture needed.
    #[test]
    fn apply_tick_predators_inflicts_real_injury_via_social_inflict_injury_on_a_real_co_located_individual_at_night(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        regions.get_mut(&region_id).unwrap().predators = PredatorGrid::new(PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 100,
            max_predators: 1,
        });

        let tick = 0; // is_night(0) == true: the first tick of the first night.
        let mut individual = social_test_individual(1, region_id, position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut individual, &mut regions, tick);
        let health_before = individual.biology.health();

        let mut individuals = vec![individual];
        let attacked = apply_tick_predators(&mut individuals, &mut regions, tick);

        assert_eq!(
            attacked,
            vec![individuals[0].id],
            "the only living individual, co-located with a freshly-spawned real predator, must \
             be the one real social::inflict_injury call lands on"
        );
        assert!(
            individuals[0].biology.health() < health_before,
            "a real co-located predator attack at night must inflict real health damage via \
             social::inflict_injury, got health {} (was {health_before})",
            individuals[0].biology.health()
        );
    }

    /// Negative mirror: [`is_night`] gates spawning entirely (Task
    /// N1.2, already proven in isolation against `ecology::PredatorGrid`
    /// directly) — this proves the *wiring*, not just the grid, respects
    /// it: even with a guaranteed-spawn config and a real living
    /// individual to spawn near, a real daytime tick produces no
    /// predator and therefore no attack.
    #[test]
    fn apply_tick_predators_never_attacks_during_the_day_even_with_a_guaranteed_spawn_config() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 11);
        let position = first_passable_tile(&regions[&region_id].map);
        regions.get_mut(&region_id).unwrap().predators = PredatorGrid::new(PredatorConfig {
            spawn_probability_per_night_tick: 1.0,
            sensing_range: 100,
            max_predators: 1,
        });

        let tick = NIGHT_LENGTH_TICKS; // is_night(NIGHT_LENGTH_TICKS) == false: the first day tick.
        assert!(!is_night(tick));
        let mut individual = social_test_individual(1, region_id, position, ActionKind::Rest, 0.5);
        advance_one_social_test_tick(&mut individual, &mut regions, tick);

        let mut individuals = vec![individual];
        let attacked = apply_tick_predators(&mut individuals, &mut regions, tick);

        assert!(
            attacked.is_empty(),
            "a real daytime tick must never produce a predator attack, even with a \
             guaranteed-spawn config"
        );
        assert_eq!(regions[&region_id].predators.predator_count(), 0);
    }

    /// `predator_attack_damage` must scale in the same direction as
    /// `apply_tick_biology`'s thermal-drift step for the exact same
    /// coefficient: lower `thermal_buffer_coefficient` (better-buffered
    /// terrain) produces a smaller real attack.
    #[test]
    fn predator_attack_damage_increases_monotonically_with_thermal_buffer_coefficient() {
        let well_buffered = predator_attack_damage(0.0);
        let fully_exposed = predator_attack_damage(1.0);
        assert_eq!(well_buffered, 0.0, "a theoretical zero-coefficient tile takes no real attack");
        assert_eq!(fully_exposed, BASE_PREDATOR_ATTACK_DAMAGE);
        assert!(
            predator_attack_damage(0.15) < predator_attack_damage(0.9),
            "well-buffered terrain's coefficient must produce less real attack damage than \
             exposed terrain's"
        );
    }

    /// Acceptance criterion: "A real individual on well-buffered
    /// terrain is measurably less likely to be successfully attacked
    /// than one on open terrain" — the same real-population comparison
    /// discipline `a_real_individual_on_better_buffered_forest_terrain_drifts_more_slowly_than_on_ice`
    /// (Task T1.3) already uses, applied here to predator damage instead
    /// of thermal drift, through the real `apply_tick_predators` pass
    /// (not just `predator_attack_damage` in isolation).
    #[test]
    fn apply_tick_predators_inflicts_less_real_damage_on_well_buffered_terrain_than_on_exposed_terrain(
    ) {
        let region_id = RegionId::new(0);
        let (ice_seed, ice_position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Ice
        });
        let (forest_seed, forest_position) = seed_with_a_tile_matching(1, region_id, |tile| {
            tile.terrain == geography::TerrainType::Forest
        });

        let real_damage_taken_from_a_forced_attack = |seed: u64, position: LocalPosition| -> f32 {
            let mut regions = discovery_test_regions(region_id, seed);
            regions.get_mut(&region_id).unwrap().predators = PredatorGrid::new(PredatorConfig {
                spawn_probability_per_night_tick: 1.0,
                sensing_range: 100,
                max_predators: 1,
            });
            let tick = 0;
            let mut individual =
                social_test_individual(1, region_id, position, ActionKind::Rest, 0.5);
            advance_one_social_test_tick(&mut individual, &mut regions, tick);
            let health_before = individual.biology.health();
            let mut individuals = vec![individual];
            apply_tick_predators(&mut individuals, &mut regions, tick);
            health_before - individuals[0].biology.health()
        };

        let ice_damage = real_damage_taken_from_a_forced_attack(ice_seed, ice_position);
        let forest_damage = real_damage_taken_from_a_forced_attack(forest_seed, forest_position);

        assert!(ice_damage > 0.0, "the Ice individual must have taken real predator damage");
        assert!(
            forest_damage < ice_damage,
            "well-buffered Forest terrain must take less real predator damage than exposed Ice \
             terrain for an otherwise identical forced attack: forest {forest_damage}, ice \
             {ice_damage}"
        );
    }

    /// Success Criterion 3's "a full night restores energy to the
    /// individual's current energy_capacity": at the most-buffered
    /// terrain (`thermal_buffer_coefficient == 0.0`), restoration is
    /// exact and deterministic every tick, never randomized.
    #[test]
    fn night_rest_restoration_is_exact_and_deterministic_at_full_shelter() {
        for tick in [0u64, 7, 100, 9_999] {
            let restoration = night_rest_restoration_per_tick(
                0.0,
                tick,
                LocalPosition { x: tick as u32 % 50, y: 3 },
                42,
            );
            assert_eq!(restoration, SHELTERED_REST_RESTORATION_PER_TICK);
        }
    }

    /// Success Criterion 3's "a real unsheltered Rest restores
    /// measurably less, with documented randomness bounds, never
    /// fully": at the least-buffered terrain
    /// (`thermal_buffer_coefficient == 1.0`), every single draw must
    /// land inside the documented band, and repeated draws must not all
    /// be identical (proving this is genuinely randomized, not a
    /// disguised flat fraction).
    #[test]
    fn night_rest_restoration_is_randomized_and_bounded_at_full_exposure() {
        let min = SHELTERED_REST_RESTORATION_PER_TICK * UNSHELTERED_REST_RESTORATION_MIN_FRACTION;
        let max = SHELTERED_REST_RESTORATION_PER_TICK * UNSHELTERED_REST_RESTORATION_MAX_FRACTION;
        let mut distinct_values = std::collections::HashSet::new();
        for tick in 0..200u64 {
            let restoration =
                night_rest_restoration_per_tick(1.0, tick, LocalPosition { x: 1, y: 1 }, 7);
            assert!(
                (min..max).contains(&restoration),
                "tick {tick}: unsheltered restoration {restoration} outside the documented \
                 band [{min}, {max})"
            );
            assert!(
                restoration < SHELTERED_REST_RESTORATION_PER_TICK,
                "unsheltered restoration must never reach the fully-sheltered rate"
            );
            distinct_values.insert(restoration.to_bits());
        }
        assert!(
            distinct_values.len() > 1,
            "200 ticks of unsheltered restoration must not all be identical — this should be \
             real per-tick randomness, not a disguised flat fraction"
        );
    }

    /// Averaged over many ticks (law of large numbers smooths out the
    /// per-tick randomness on the unsheltered side), well-buffered
    /// Forest terrain must restore measurably more than exposed Ice
    /// terrain — the same "lower coefficient = better buffered = bigger
    /// effect" direction every other thermal-buffer-scaled mechanic in
    /// this file already has.
    #[test]
    fn night_rest_restoration_is_higher_on_average_on_well_buffered_terrain_than_on_exposed_terrain(
    ) {
        let forest_coefficient = geography::TerrainType::Forest.thermal_buffer_coefficient();
        let ice_coefficient = geography::TerrainType::Ice.thermal_buffer_coefficient();
        let samples = 2_000u64;
        let mean = |coefficient: f32| -> f32 {
            (0..samples)
                .map(|tick| {
                    night_rest_restoration_per_tick(
                        coefficient,
                        tick,
                        LocalPosition { x: 2, y: 2 },
                        99,
                    )
                })
                .sum::<f32>()
                / samples as f32
        };
        let forest_mean = mean(forest_coefficient);
        let ice_mean = mean(ice_coefficient);
        assert!(
            forest_mean > ice_mean,
            "well-buffered Forest's average night-Rest restoration ({forest_mean}) must exceed \
             exposed Ice's ({ice_mean})"
        );
    }

    /// A real Rest at any other time of day, or by any non-Rest action,
    /// is completely unaffected by this mechanic — only pays the
    /// ordinary flat passive drain, same as before Task E2.1.
    #[test]
    fn only_a_real_night_rest_gets_restoration_every_other_combination_still_drains() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let mut empty_food = ForagingGrid::generate(
            &region_map,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            50,
        );
        let forest_coefficient = geography::TerrainType::Forest.thermal_buffer_coefficient();

        // Day Rest: ordinary drain, not restoration.
        let mut day_rest_bio = BiologicalState::founder(Sex::Female);
        day_rest_bio.adjust_energy(-0.3).unwrap();
        let before = day_rest_bio.energy();
        apply_tick_biology(
            &mut day_rest_bio,
            100_000.0,
            ActionIntent { kind: ActionKind::Rest },
            LocalPosition { x: 0, y: 0 },
            &mut empty_food,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            forest_coefficient,
            None,
            DAY_LENGTH_TICKS / 2, // a real day tick.
            0,
        );
        assert!(day_rest_bio.energy() < before, "Rest by day must still drain, not restore");

        // Night, non-Rest action: ordinary drain, not restoration.
        let mut night_noop_bio = BiologicalState::founder(Sex::Female);
        night_noop_bio.adjust_energy(-0.3).unwrap();
        let before = night_noop_bio.energy();
        apply_tick_biology(
            &mut night_noop_bio,
            100_000.0,
            ActionIntent { kind: ActionKind::NoOp },
            LocalPosition { x: 0, y: 0 },
            &mut empty_food,
            false,
            &MetabolicConfig::default(),
            None,
            0.5,
            forest_coefficient,
            None,
            0, // a real night tick.
            0,
        );
        assert!(
            night_noop_bio.energy() < before,
            "a non-Rest action at night must still drain, not restore"
        );
    }

    /// Success Criterion 3's third bullet: restoration is capped at
    /// `energy_capacity`, provable against a starving individual whose
    /// capacity has already shrunk — a real night Rest cannot bring
    /// `energy` any higher than that already-reduced ceiling, even
    /// across many consecutive sheltered-Rest ticks.
    #[test]
    fn apply_tick_biology_a_real_night_rest_never_restores_energy_past_a_reduced_capacity() {
        let region_id = RegionId::new(0);
        let region_map = generate_region(50, region_id);
        let mut empty_food = ForagingGrid::generate(
            &region_map,
            &ForagingConfig {
                placement_probability: 0.0,
                ..ForagingConfig::default()
            },
            50,
        );
        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_energy_capacity(-0.6).unwrap(); // capacity now 0.4
        bio.adjust_energy(-1.0).unwrap(); // drive current energy down to its floor, 0.0

        for tick in 0..NIGHT_LENGTH_TICKS {
            apply_tick_biology(
                &mut bio,
                100_000.0,
                ActionIntent { kind: ActionKind::Rest },
                LocalPosition { x: 0, y: 0 },
                &mut empty_food,
                false,
                &MetabolicConfig::default(),
                None,
                0.5,
                0.0, // fully sheltered: the fastest possible restoration
                None,
                tick,
                0,
            );
            assert!(
                bio.energy() <= bio.energy_capacity() + 1e-6,
                "energy must never exceed the reduced energy_capacity, even mid-restoration"
            );
        }
        assert!(
            (bio.energy() - bio.energy_capacity()).abs() < 1e-4,
            "many sheltered Rest ticks should fully restore energy up to the reduced ceiling: \
             energy {}, capacity {}",
            bio.energy(),
            bio.energy_capacity()
        );
        assert!(
            (bio.energy_capacity() - 0.4).abs() < 1e-4,
            "capacity itself must be untouched by Rest — only food can raise it"
        );
    }

    // --- Lifetime brain conversion ---

    /// Direct proof of [`apply_lifetime_brain_conversion`] in isolation,
    /// against a real, trained `TabularBrain` — the same "drive real
    /// decide/learn cycles, then prove the round trip preserves them
    /// byte-for-byte" shape `evolution::lifetime_conversion`'s own
    /// tests use, just exercised through this crate's real live-tick
    /// wiring point instead of calling `convert_brain` directly.
    #[test]
    fn apply_lifetime_brain_conversion_preserves_every_learned_value_exactly_for_a_real_tabular_brain(
    ) {
        let region_id = RegionId::new(0);
        let mut individual = SimIndividual::new(
            IndividualId::new(1),
            region_id,
            LocalPosition { x: 5, y: 5 },
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            BiologicalState::founder(Sex::Female),
            Box::new(brain_tabular::TabularBrain::new(
                1,
                brain_tabular::TabularConfig::default(),
            )),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        // Drive real decide/learn cycles directly against the brain so
        // there is real, non-default Q-table state to either preserve
        // or lose — mirrors `lifetime_conversion`'s own
        // `trained_tabular_snapshot` test fixture.
        let obs = Observation::zeroed();
        for _ in 0..20 {
            let action = individual.brain.decide(&obs);
            individual.brain.learn(&Experience {
                observation: obs,
                action,
                reward: 1.0,
                next_observation: obs,
                next_action: Some(ActionIntent { kind: ActionKind::Rest }),
                terminal: false,
            });
        }
        let before = individual.brain.snapshot();
        assert!(
            !before.payload.is_empty(),
            "the Q-table must have real learned state before conversion for this test to mean \
             anything"
        );

        let converted = apply_lifetime_brain_conversion(&mut individual);

        assert!(
            converted,
            "a real individual's own snapshot must always be decodable by its own architecture"
        );
        assert_eq!(
            individual.brain.snapshot().payload,
            before.payload,
            "a same-architecture lifetime conversion must preserve every learned Q-value exactly \
             — this population never holds a second architecture to convert to"
        );
    }

    /// Real-tick-loop proof that
    /// [`LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION`]'s milestone fires
    /// exactly once, on the exact real tick an individual's own
    /// `age_ticks` first crosses half its own inherited `lifespan_ticks`
    /// — not on every tick afterward, and not early.
    #[test]
    fn advance_individual_one_tick_fires_the_lifetime_brain_conversion_exactly_once_at_the_real_age_milestone(
    ) {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 5);
        let position = first_passable_tile(&regions.get(&region_id).unwrap().map);
        let lifespan_ticks = 20.0;
        let traits = biology::Traits::with_lifespan_range(
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            lifespan_ticks,
            0.5,
            &biology::LifespanRange {
                min_ticks: lifespan_ticks,
                max_ticks: lifespan_ticks,
            },
        );
        let mut individual = SimIndividual::new(
            IndividualId::new(1),
            region_id,
            position,
            traits,
            BiologicalState::founder(Sex::Female),
            Box::new(brain_tabular::TabularBrain::new(
                3,
                brain_tabular::TabularConfig::default(),
            )),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );

        // Stops well short of tick 20, where `lifespan_ticks` itself
        // (20.0) is reached and a real, *expected* old-age death fires
        // — this test is only about the 0.5-fraction milestone at tick
        // 10, not about outliving the individual's own full lifespan.
        let mut converted_ticks = Vec::new();
        for tick in 1..=15u64 {
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
            assert!(
                outcome.alive,
                "this test's short window on default traits, well short of lifespan_ticks, must \
                 not see a real death from passive drift alone, tick {tick}"
            );
            if outcome.brain_converted {
                converted_ticks.push(tick);
            }
        }

        assert_eq!(
            converted_ticks,
            vec![10],
            "a real age milestone at 0.5 * lifespan_ticks (20.0) must fire exactly once, on the \
             exact tick age_ticks first reaches 10.0, got {converted_ticks:?}"
        );
    }

    /// Honesty check on the documented checkpoint-restart limitation:
    /// an individual whose `age_ticks` is already past the milestone
    /// before this run even starts (standing in for a real individual
    /// restored from a checkpoint after a real restart) never crosses
    /// it again — the trigger is a real `before`/`after` crossing
    /// detection, not a stored "have I converted yet" flag, so there is
    /// genuinely nothing left to cross.
    #[test]
    fn an_individual_already_past_the_milestone_before_this_run_never_converts_during_it() {
        let region_id = RegionId::new(0);
        let mut regions = discovery_test_regions(region_id, 9);
        let position = first_passable_tile(&regions.get(&region_id).unwrap().map);
        let lifespan_ticks = 20.0;
        let traits = biology::Traits::with_lifespan_range(
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            lifespan_ticks,
            0.5,
            &biology::LifespanRange {
                min_ticks: lifespan_ticks,
                max_ticks: lifespan_ticks,
            },
        );
        let mut biology = BiologicalState::founder(Sex::Female);
        biology
            .advance_age(15.0, lifespan_ticks)
            .expect("a living founder's age always advances");
        let mut individual = SimIndividual::new(
            IndividualId::new(1),
            region_id,
            position,
            traits,
            biology,
            Box::new(brain_tabular::TabularBrain::new(
                4,
                brain_tabular::TabularConfig::default(),
            )),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            InteractionHistory::new(InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );

        for tick in 1..=4u64 {
            let outcome = advance_individual_one_tick(
                &mut individual,
                &mut regions,
                &WorldTopology::flat_six_region_grid(),
                &BoundaryConfig::default(),
                &MetabolicConfig::default(),
                tick,
            );
            assert!(
                !outcome.brain_converted,
                "an individual already past the milestone before this run started must never \
                 cross it again, tick {tick}"
            );
        }
    }
}
