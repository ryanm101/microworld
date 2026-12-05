//! The `Event` enum, its bounded per-region log, and (as of Task D2.2)
//! real event detection. `EventLog` follows the exact same bounded-FIFO
//! discipline as `social::InteractionHistory` (see
//! `crates/social/src/history.rs`): one log instance per region, oldest
//! entry evicted first once the configured capacity is reached. A
//! chronicle event, once it happened, never gets "more recent" by
//! happening again, so there is no refresh/touch concept here, exactly
//! as that module's doc comment already argues for interaction records.
//!
//! ## Detection architecture (Task D2.2)
//!
//! `SPEC-discovery-and-chronicle.md`'s own suggested signature is
//! `fn detect_events(population: &RegionPopulation, tick: u64) -> Vec<Event>`
//! — but `RegionPopulation` lives in `applications/region-node`, a
//! *binary* crate `crates/chronicle` cannot depend on (and must not:
//! see `lib.rs`'s "Architectural invariant"). The chosen, architecturally
//! honest resolution: `crates/chronicle` defines its own minimal
//! per-individual snapshot type, [`IndividualSnapshot`] — not a
//! reference into any caller's live state, but small owned/`Copy`
//! facts a caller assembles once per tick from whatever real state it
//! holds. `detect_events` is then a pure function of
//! `&[IndividualSnapshot]` plus the already-real `death_ticks` map
//! (`applications/region-node::RegionPopulation::death_ticks`'s own
//! shape, reused structurally even though chronicle can't name that
//! struct) and the current `tick`. No adapter/glue needs to live in
//! `region-node` *for this task* — that caller-side assembly is real
//! future wiring work (not yet done; every current test in this file
//! constructs `IndividualSnapshot`s directly from real `biology`/
//! `social` mechanism calls, which is what "not synthetic fixtures
//! only" means here: the *values* are produced by real mutators, even
//! though the live `region-node` tick loop doesn't yet call into this
//! module — see this crate's final task report for that named
//! follow-up).
//!
//! Each `IndividualSnapshot` field is deliberately either:
//! - a real `biology` type passed by value (`BiologicalState` is
//!   `Copy`, `lifespan_ticks` is a plain `f32`), since `DeathCause`
//!   inference is cheapest and most honest when it reuses the real
//!   vitals/threshold getters `biology`/`metabolism` already define,
//!   rather than chronicle re-deriving a parallel copy; or
//! - a plain `bool`/`Option<f32>` fact that some OTHER crate's real
//!   mechanism already computed (e.g. "did `Manipulate` produce
//!   `simulation_core::ManipulateOutcome::Combined` this tick") —
//!   deliberately *not* the richer types those facts came from
//!   (`materials::MaterialProperties`, `ecology::ResourceKind`,
//!   `communication::SignalId`), so this crate's dependency surface
//!   stays exactly as minimal as detection actually requires (see
//!   `Cargo.toml`'s comment). A caller that already evaluated e.g.
//!   `simulation_core::qualifies_for_hunting(...)` for its own tick
//!   logic hands chronicle the resulting `bool`, not the tool's
//!   `MaterialProperties`.
//!
//! "First X event" bookkeeping (Success Criterion 3's "first
//! tool-assisted successful hunt," etc.) is deliberately **not**
//! `detect_events`'s job: it reports every tick a condition is newly
//! true, which keeps it a pure function of its inputs alone (no
//! "have I already seen this" state to thread through). Whether only
//! the *first* occurrence becomes a narrated milestone is a consuming
//! caller's policy (e.g. check `EventLog::events()` for an existing
//! variant of the same kind before calling `EventLog::record`) — the
//! simpler, honest split per the task's own framing of this choice.
//!
//! ## Sustainable-harvest detection (Task D3.1)
//!
//! Investigated first, per the task: does `ecology::ForagingGrid`/its
//! private `FoodPatch` currently expose *any* way to know "who
//! harvested this patch, and when, across multiple visits"? Confirmed
//! by direct inspection of `crates/ecology/src/foraging.rs` — no.
//! `FoodPatch` is `{ x, y, pool: ResourcePool }`; `consume_at_with_kind`
//! takes only `(x, y, amount)` and returns `(f32, Option<ResourceKind>)`
//! — no individual identity in or out, no visit history, no per-patch
//! record of anything beyond the current `ResourcePool`.
//!
//! That sounds like it argues for option (a) from the task (a small,
//! additive `last_harvester`-style field on `FoodPatch`) — but it
//! doesn't, once you notice *who already knows who's harvesting*: the
//! caller driving `ForagingGrid::consume_at_with_kind(x, y, amount)` is,
//! by construction, the same code that already knows which
//! `IndividualId` is performing that tick's `Ingest`/forage action — it
//! supplies `(x, y)` itself. Ecology never needs to echo "who harvested"
//! back to a caller that already knew the answer before making the
//! call. So the real narrower technical question the spec/task frame
//! ("derivable from existing data alone, or needs a new per-patch
//! record?") has a third answer neither option names directly: *neither
//! crate's existing data is what's missing — what's missing is
//! somewhere to accumulate the fact across multiple ticks*, and that
//! accumulation is chronicle's job already (see `EventLog`, which
//! already holds its own `&mut self`-mutated bookkeeping — chronicle's
//! own internal state, never simulation state). This is option (b) from
//! the task, chosen for being strictly more honest about "zero new
//! simulation mechanics": `crates/ecology` is touched **not at all** by
//! this task (confirmed: `crates/chronicle/Cargo.toml` still declares
//! only `biology`, `identifiers`, `serde` — see `lib.rs`'s architectural
//! test, unchanged by this task, which is itself evidence this file's
//! reasoning holds).
//!
//! [`PatchId`] is therefore a plain `(x, y)` pair with no connection to
//! `ecology` at all — chronicle names its own minimal shape, exactly the
//! same "pass a plain fact, not the richer type it came from" discipline
//! `IndividualSnapshot`'s fields already follow for every other event
//! kind (see this file's "Detection architecture" section above).
//! [`HarvestVisit`] is the one real fact a caller assembles per visit
//! from its own already-real `ForagingGrid::consume_at_with_kind` call:
//! `drove_to_exactly_zero` is derivable from that function's own
//! documented `ResourcePool::consume` semantics (requesting more than
//! remaining stock caps the actual amount removed at exactly what was
//! left, driving quantity to exactly `0.0`) — a caller compares the
//! amount it asked for against the amount actually consumed, or simply
//! checks the resulting quantity directly if it already tracks that;
//! either way this is a real fact about real ecology state, not a
//! fabricated flag.
//!
//! [`SustainableHarvestTracker`] is deliberately **not** folded into
//! `detect_events`: that function's own contract (this file's module
//! doc, "Detection architecture") is a pure function of one tick's
//! snapshot with no hidden state, which is correct for every *single-
//! tick* fact (a hunt either succeeded this tick or it didn't) but
//! cannot be correct for "repeatedly returning... across multiple
//! visits," which is irreducibly a multi-tick accumulation. Rather than
//! smuggle hidden cross-tick state into a function whose whole
//! documented value is having none, this is its own small, explicitly
//! stateful type — the same honest category `EventLog` itself already
//! occupies (chronicle-owned bookkeeping, mutated via `&mut self`, never
//! simulation state) — with its own narrow, auditable contract: record
//! one real visit, get back `Some(Event::SustainableHarvestObserved)`
//! on exactly the one tick a given `(individual, patch)` pair first
//! crosses the sustained-non-depleting-visit threshold, `None`
//! otherwise, forever after (not re-emitted on every later qualifying
//! revisit) unless that pair's count is reset by a real depleting visit
//! and later earns it again from a fresh run.

use biology::BiologicalState;
use identifiers::{IndividualId, RegionId};
use std::collections::{HashMap, HashSet};

/// A signal/outcome association's `memory::AssociativeMemory::strength_for`
/// value is "confident" once it reaches this value. **Placeholder, not
/// calibrated** against real measured distributions — same status as
/// every other threshold `SPEC-discovery-and-chronicle.md`'s Open
/// Questions section explicitly flags as pending a calibration pass.
/// Chosen only for its shape: `AssociativeMemory::observe`'s default
/// `reinforcement_amount` is `0.1` per consistent reinforcement, so
/// `0.5` requires roughly 4-5 consistent reinforcements from scratch —
/// "more than a fluke, not yet asserting near-certainty."
pub const SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD: f32 = 0.5;

/// One individual's real, per-tick facts — the minimal "population
/// snapshot" unit `detect_events` operates on. See this file's module
/// doc ("Detection architecture") for why this type exists instead of
/// chronicle depending on `simulation-core`/`region-node` directly, and
/// for why each field is shaped the way it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IndividualSnapshot {
    pub individual: IndividualId,
    /// This individual's current (if alive) or last-known (if it died
    /// this exact tick — see `detect_events`'s `death_ticks` parameter)
    /// biological vitals.
    pub biology: BiologicalState,
    /// This individual's inherited `biology::Traits::lifespan_ticks` —
    /// needed to tell `DeathCause::OldAge` apart from a health-based
    /// death; see [`infer_death_cause`]'s doc comment.
    pub lifespan_ticks: f32,
    /// This tick's `Ingest` succeeded on a live hunted `ResourceKind`
    /// (`AnimalBiomass`/`Fish`) while holding a tool qualifying per
    /// `simulation_core::qualifies_for_hunting` — the real trigger for
    /// [`Event::ToolAssistedHuntSucceeded`].
    pub tool_assisted_hunt_succeeded: bool,
    /// This tick's `Ingest` succeeded on `ResourceKind::Carrion` — the
    /// real trigger for [`Event::ScavengedCarrion`].
    pub scavenged_carrion: bool,
    /// This tick's `Manipulate` produced
    /// `simulation_core::ManipulateOutcome::Combined` — the real
    /// trigger for [`Event::CraftedObject`].
    pub crafted_object: bool,
    /// The strongest current `memory::AssociativeMemory::strength_for`
    /// value among this individual's learned signal/outcome
    /// associations, if it has learned any at all. Compared against
    /// [`SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`] to trigger
    /// [`Event::SignalOutcomeAssociationLearned`].
    pub strongest_signal_outcome_strength: Option<f32>,
    /// Whether a `social::inflict_injury` call landed on this
    /// individual at (or very near) this tick — the direct signal
    /// [`infer_death_cause`] prefers over the indirect hunger/energy
    /// inference when available. **Now real**, not the permanent
    /// `false` this field used to be stuck at: `applications/
    /// region-node` now has a real `social::inflict_injury` call site
    /// (`crates/simulation-core`'s `apply_tick_social_interactions`,
    /// dispatched from a live `motor::ActionKind::Strike` against a
    /// real adjacent individual), and sets this field from whether the
    /// individual's own `SimIndividual::interaction_history` gained a
    /// real `social::InteractionKind::Injury` record at this exact
    /// tick. `DeathCause::Injury` is therefore now reachable from real
    /// gameplay, not just from this file's own unit tests.
    pub recently_injured: bool,
    /// Whether a real `ecology::PredatorGrid`-driven predator attack
    /// landed on this individual at this exact tick — Task N2.3
    /// (`SPEC-nature-predators-and-nightfall.md`), the direct, non-
    /// inferred signal [`infer_death_cause`] now checks *before*
    /// [`recently_injured`] (see that function's doc comment for the
    /// exact priority reasoning). This is a genuinely different real
    /// fact from `recently_injured`: a predator is plain position-and-
    /// state world data, never an `IndividualId`-bearing
    /// `SimIndividual` (see `ecology::predators`'s own module doc), so
    /// a predator attack can never produce a `social::
    /// InteractionKind::Injury` `interaction_history` record the way a
    /// `Strike` does — this field is set directly from
    /// `simulation_core::apply_tick_predators`'s own returned
    /// `Vec<IndividualId>` of who it actually hit this tick, the same
    /// "a caller hands chronicle the real fact it already computed, not
    /// a richer type" discipline every other field on this struct
    /// already follows (see this file's module doc, "Detection
    /// architecture").
    pub recently_attacked_by_predator: bool,
    /// This exact tick's `biology::apply_thirst_consequences` call was
    /// the one that drove `health` to `0.0` — the thirst/drinking gap-
    /// closing task's own direct, non-inferred signal for
    /// `DeathCause::Dehydration`, mirroring
    /// [`recently_attacked_by_predator`]'s exact "direct fact, checked
    /// first" shape (see [`infer_death_cause`]'s doc comment for the
    /// full priority order). Set directly from
    /// `simulation_core::IngestOutcome::dehydration_fatal`/
    /// `simulation_core::TickOutcome::dehydration_fatal`, never
    /// inferred after the fact — same "a caller hands chronicle the
    /// real fact it already computed" discipline every field on this
    /// struct already follows.
    pub recently_dehydrated: bool,
}

/// Infers why an individual died from only its final `BiologicalState`
/// snapshot, its inherited lifespan, and whether a recent injury is
/// known — the honest limit of what a single post-death snapshot can
/// support, not a richer taxonomy this project doesn't have the
/// mechanics (or the per-tick history) to back up.
///
/// **SPEC-energy-and-nutrition.md made this function unambiguous**:
/// before that spec, hunger and energy each drove `health` down via
/// their own independent curve, so a death with both onsets crossed at
/// once couldn't honestly be attributed to one over the other —
/// `Unknown` existed specifically for that case. Under the new model,
/// sustained hunger drains `BiologicalState::energy_capacity` instead of
/// `health`, and that ceiling reaching exactly `0.0` is itself the one
/// and only starvation-related fatal event (`BiologicalState::
/// adjust_energy_capacity`'s own direct death trigger) — there is no
/// longer a second, independently-damaging curve to disambiguate
/// against. The old "exhaustion" mechanism (energy deficit draining
/// health) is retired outright, not replaced (see
/// `biology::metabolism`'s own doc comment): `energy` alone can never
/// be fatal anymore, so it contributes nothing to this function at all.
///
/// **`OldAge` is fully determined, not inferred.** The two mechanisms
/// that can flip `BiologicalState::is_alive()` to `false` without
/// touching `health` at all — `BiologicalState::advance_age` (age
/// crossing `lifespan_ticks`) and `BiologicalState::
/// adjust_energy_capacity` (capacity crossing `0.0`) — are both checked
/// explicitly below, in that order, rather than inferred by exclusion.
/// `simulation_core::apply_tick_biology` only calls `advance_age` after
/// `apply_metabolic_consequences` (the capacity-depletion step), and
/// `advance_age` immediately errors out on an individual that
/// mechanism already killed this same tick (`BiologicalState`'s
/// dead-individual guard) — so `age_ticks() >= lifespan_ticks` at the
/// exact tick death was first noticed is a deterministic proof the
/// cause was age, not a guess, and the same determinism means a
/// capacity-collapse death this tick cannot also show `age_ticks()`
/// having just crossed `lifespan_ticks` via this tick's own
/// (never-run) `advance_age` call.
///
/// **`Starvation` is now a direct check, not an inference**:
/// `energy_capacity() <= 0.0` with `health() > 0.0` and age not yet
/// crossed is, by construction (nothing else can zero capacity or flip
/// `is_alive()` without zeroing health), proof the capacity ceiling
/// itself was the fatal event.
///
/// `Unknown` is returned if `health() > 0.0` but neither age nor
/// capacity explain it (a safety net for a death mechanism this project
/// doesn't have today, not a reachable case), and if `health() <= 0.0`
/// but no recent injury/predator attack is known either (the identical
/// safety net one level down, for a health-zeroing mechanism this
/// project doesn't have — `Starvation`/`Exhaustion` can no longer reach
/// zero health at all, so this branch is honestly narrower than it used
/// to be).
///
/// **`Predation` takes priority over `Injury`**, checked first, for the
/// same reason direct signals always win over an indirect inference:
/// `recently_attacked_by_predator` is a real, direct fact tagged at the
/// moment of attack (Task N2.3,
/// `simulation_core::apply_tick_predators`'s own returned victim list),
/// never an inference. A fatal predator attack can never also be
/// tagged `Injury`: `recently_attacked_by_predator` and
/// `recently_injured` are set from two structurally distinct real facts
/// (a `PredatorGrid` hit vs. a `social::InteractionKind::Injury`
/// `interaction_history` record — see both fields' own doc comments), so
/// there is no ambiguity to resolve between them beyond this priority
/// order, which only matters for the (today unreachable, since nothing
/// currently lets a predator-killed individual also register a `Strike`
/// at the same tick) hypothetical case both are simultaneously true.
///
/// **`Dehydration` is checked first among the three health-zeroing
/// causes**, ahead of `Predation`/`Injury` — the thirst/drinking gap-
/// closing task's own addition. `recently_dehydrated` is, if anything,
/// a *more* direct signal than the other two: it's set from
/// `biology::apply_thirst_consequences`'s own return value at the exact
/// instant its own `adjust_health` call drove health to zero (see that
/// function's doc comment), rather than re-derived from a separate
/// `interaction_history`/victim-list lookup the way `recently_injured`/
/// `recently_attacked_by_predator` are. In practice none of the three
/// can co-occur today: `simulation_core::advance_individual_one_tick`
/// (which runs `apply_thirst_consequences` via `apply_tick_biology`)
/// completes, for every individual, before `apply_tick_predators`/
/// `apply_tick_social_interactions` run for that same tick, and both of
/// those already skip an individual `BiologicalState::is_alive()`
/// already reports dead — so a dehydration death this tick forecloses
/// the other two for that same tick by construction, the same way
/// `Predation`/`Injury` already foreclose each other. This ordering is
/// therefore, like that one, only a safety net for a hypothetical
/// simultaneous case, not a decision that changes any real outcome
/// today.
pub fn infer_death_cause(
    biology: &BiologicalState,
    lifespan_ticks: f32,
    recently_injured: bool,
    recently_attacked_by_predator: bool,
    recently_dehydrated: bool,
) -> DeathCause {
    if biology.health() > 0.0 {
        // `health() > 0.0` already proves the cause wasn't a health-
        // zeroing mechanism (`Injury`/`Predation`/`Dehydration` —
        // starvation and exhaustion can no longer zero health at all
        // under this model) — see this function's doc comment. Age and
        // capacity are both checked explicitly rather than inferred by
        // exclusion: asserting "these are the only two possibilities"
        // forever, without checking, would silently start lying the
        // day a future biology change adds a third one.
        if biology.age_ticks() >= lifespan_ticks {
            return DeathCause::OldAge;
        }
        return if biology.energy_capacity() <= 0.0 {
            DeathCause::Starvation
        } else {
            // A real "don't know" — unreachable through any mutator
            // this codebase has today, but the honest answer if it
            // ever became reachable, not a confident guess.
            DeathCause::Unknown
        };
    }
    if recently_dehydrated {
        return DeathCause::Dehydration;
    }
    if recently_attacked_by_predator {
        return DeathCause::Predation;
    }
    if recently_injured {
        return DeathCause::Injury;
    }
    DeathCause::Unknown
}

/// Detects every milestone that's true *this tick*, from real,
/// caller-assembled per-individual facts plus the already-real
/// `death_ticks` bookkeeping (`applications/region-node::RegionPopulation::death_ticks`'s
/// own shape: tick each individual was first noticed dead). Pure: the
/// same `snapshot`/`death_ticks`/`tick` always produces the same
/// `Vec<Event>`, with no internal state carried between calls (see this
/// file's module doc, "Detection architecture"). Does **not** de-duplicate
/// "first occurrence" milestones across calls — see that same section
/// for why that's deliberately a caller-side policy, not this
/// function's job.
///
/// An individual only produces [`Event::IndividualDied`] if
/// `death_ticks` records it as having died at exactly `tick` — a
/// corpse already dead on a previous tick (still present in a caller's
/// in-memory population for `CORPSE_RETENTION_TICKS`-style bookkeeping)
/// produces no event on later ticks it merely continues to be dead.
pub fn detect_events(
    snapshot: &[IndividualSnapshot],
    death_ticks: &HashMap<IndividualId, u64>,
    tick: u64,
) -> Vec<Event> {
    let mut events = Vec::new();
    for entry in snapshot {
        if entry.tool_assisted_hunt_succeeded {
            events.push(Event::ToolAssistedHuntSucceeded {
                individual: entry.individual,
                tick,
            });
        }
        if entry.scavenged_carrion {
            events.push(Event::ScavengedCarrion {
                individual: entry.individual,
                tick,
            });
        }
        if entry.crafted_object {
            events.push(Event::CraftedObject {
                individual: entry.individual,
                tick,
            });
        }
        if entry
            .strongest_signal_outcome_strength
            .is_some_and(|strength| strength >= SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD)
        {
            events.push(Event::SignalOutcomeAssociationLearned {
                individual: entry.individual,
                tick,
            });
        }
        if death_ticks.get(&entry.individual) == Some(&tick) {
            let cause = infer_death_cause(
                &entry.biology,
                entry.lifespan_ticks,
                entry.recently_injured,
                entry.recently_attacked_by_predator,
                entry.recently_dehydrated,
            );
            events.push(Event::IndividualDied {
                individual: entry.individual,
                cause,
                tick,
            });
        }
    }
    events
}

/// Identifies a foraging patch by its grid location. Deliberately a
/// plain `(x, y)` pair chronicle defines for itself — see this file's
/// "Sustainable-harvest detection (Task D3.1)" module doc section for
/// why this carries zero dependency on `ecology`, even though the
/// coordinate scheme matches `ecology::ForagingGrid::consume_at_with_kind`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatchId {
    pub x: u32,
    pub y: u32,
}

impl PatchId {
    pub fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

/// One real harvest visit fact a caller assembles from its own
/// `ecology::ForagingGrid::consume_at_with_kind` call — see this file's
/// "Sustainable-harvest detection" module doc section for how
/// `drove_to_exactly_zero` is derived from that function's real
/// `ResourcePool::consume` semantics, not fabricated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HarvestVisit {
    pub individual: IndividualId,
    pub patch: PatchId,
    /// Whether this exact visit left the patch at exactly `0.0` —
    /// `ResourcePool`'s own logistic-regen physics (see
    /// `crates/ecology/src/lib.rs`'s module doc) make this the real
    /// precondition that breaks a sustainable-harvest pattern.
    pub drove_to_exactly_zero: bool,
}

/// How many consecutive, non-depleting visits by the same individual to
/// the same patch count as "repeatedly returning... without ever
/// driving it to exactly zero" (Success Criterion 4). **Placeholder,
/// not calibrated** — same status as [`SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`]
/// and every other threshold `SPEC-discovery-and-chronicle.md`'s Open
/// Questions section flags as pending a calibration pass. Chosen only
/// for its shape: `1` would mean "visited once and didn't happen to
/// empty it," which is not "repeatedly"; `3` is the smallest count that
/// is unambiguously more than a single fluke.
pub const SUSTAINABLE_HARVEST_VISIT_THRESHOLD: usize = 3;

/// Accumulates real [`HarvestVisit`] facts across ticks and detects the
/// already-real sustainable-harvesting pattern described by Success
/// Criterion 4: the same individual returning to the same patch
/// repeatedly without ever driving it to exactly zero. See this file's
/// "Sustainable-harvest detection (Task D3.1)" module doc section for
/// why this is its own small stateful type rather than part of
/// [`detect_events`]. Chronicle-owned bookkeeping only — this struct
/// never holds, nor mutates, any simulation-state type.
#[derive(Debug, Clone, Default)]
pub struct SustainableHarvestTracker {
    /// Consecutive non-depleting visit count per `(individual, patch)`
    /// pair observed so far. Reset to absent (removed) the moment a
    /// visit to that pair drives the patch to exactly zero.
    consecutive_non_depleting_visits: HashMap<(IndividualId, PatchId), usize>,
    /// `(individual, patch)` pairs that have already earned exactly one
    /// `SustainableHarvestObserved` event off their current
    /// (uninterrupted-by-a-zero) run of visits — prevents re-emitting on
    /// every further qualifying revisit. Cleared for a pair the moment
    /// that pair's count resets, so a later fresh run can earn it again.
    already_emitted_this_run: HashSet<(IndividualId, PatchId)>,
}

impl SustainableHarvestTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one real harvest visit at `tick`. Returns
    /// `Some(Event::SustainableHarvestObserved)` on exactly the one tick
    /// a given `(individual, patch)` pair's consecutive non-depleting
    /// visit count first reaches [`SUSTAINABLE_HARVEST_VISIT_THRESHOLD`]
    /// since its last reset; `None` on every other call, including every
    /// later revisit in the same qualifying run and every visit that
    /// drives the patch to exactly zero (which also resets that pair's
    /// count, per Success Criterion 4's "never driving it to exactly
    /// zero").
    pub fn record_visit(&mut self, visit: HarvestVisit, tick: u64) -> Option<Event> {
        let key = (visit.individual, visit.patch);
        if visit.drove_to_exactly_zero {
            self.consecutive_non_depleting_visits.remove(&key);
            self.already_emitted_this_run.remove(&key);
            return None;
        }
        let count = self.consecutive_non_depleting_visits.entry(key).or_insert(0);
        *count += 1;
        if *count >= SUSTAINABLE_HARVEST_VISIT_THRESHOLD
            && self.already_emitted_this_run.insert(key)
        {
            return Some(Event::SustainableHarvestObserved {
                individual: visit.individual,
                tick,
            });
        }
        None
    }
}

/// Why an individual died. Deliberately scoped to the death mechanisms
/// that are *already real* in this codebase today (confirmed by
/// inspection, not invented): `biology::metabolism::
/// apply_metabolic_consequences` drains `BiologicalState::
/// energy_capacity` from sustained hunger, which reaching exactly `0.0`
/// is the fatal event (`Starvation` — SPEC-energy-and-nutrition.md;
/// `Exhaustion` is kept as an enum variant but is no longer reachable,
/// see that variant's own doc comment); `social::interaction::
/// inflict_injury` drains health directly, called either from a
/// `Strike` (`Injury`) or from a real `ecology::PredatorGrid` attack
/// (`Predation` — Task N2.3,
/// `SPEC-nature-predators-and-nightfall.md`; see
/// [`IndividualSnapshot::recently_attacked_by_predator`]'s doc comment
/// for how this is tagged from the real attack fact itself, not
/// inferred after the fact); `BiologicalState::advance_age` kills once
/// `age_ticks` reaches the individual's inherited `lifespan_ticks`
/// (`OldAge`). `applications/region-node`'s own doc comment on
/// `RegionPopulation::CORPSE_RETENTION_TICKS` states plainly that "no
/// cause-of-death tracking" exists yet — so this enum is not read from
/// any existing field; it is the real, honestly-scoped set of
/// mechanisms D2.2's detection logic (see `events.rs`'s
/// [`infer_death_cause`]) disambiguates between from a post-death
/// `BiologicalState` snapshot, not a guess at a richer taxonomy this
/// project doesn't have the mechanics to support.
///
/// `Unknown` is Task D2.2's own addition, added deliberately rather
/// than silently guessing in the real cases
/// [`infer_death_cause`](crate::events::infer_death_cause) can actually
/// reach: `health() > 0.0` with neither age nor `energy_capacity`
/// explaining it, or `health() <= 0.0` with no recent injury/predator
/// attack known — both safety nets for a death mechanism this project
/// doesn't have today, not cases real `region-node` state can currently
/// reach. Per this project's stated zero tolerance for asserting a
/// classification that isn't earned by the data, both cases get an
/// honestly-named "don't know" variant instead of a fabricated best
/// guess.
///
/// **Historical note on `Starvation`/`Exhaustion`'s original
/// ambiguity**: before SPEC-energy-and-nutrition.md, hunger and energy
/// each drove `health` down via their own independent curve, so a death
/// with both onsets crossed at once genuinely could not be attributed
/// to one over the other — that was `Unknown`'s original motivating
/// case. That ambiguity is now structurally impossible: sustained
/// hunger drains `BiologicalState::energy_capacity` instead of
/// `health`, and the old energy-deficit "exhaustion" health-damage
/// branch was retired outright (see `biology::metabolism`'s doc
/// comment) rather than retargeted, so there is only one food-related
/// threshold left to cross, not two independently-damaging ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DeathCause {
    /// `BiologicalState::energy_capacity` reached exactly `0.0` — the
    /// single unambiguous food-related death under
    /// SPEC-energy-and-nutrition.md's model (see
    /// [`infer_death_cause`]'s doc comment).
    Starvation,
    /// **Retired as a reachable death cause by SPEC-energy-and-
    /// nutrition.md.** Before that spec, sustained low `energy` drove
    /// `health` to zero independently of hunger. Under the new model,
    /// `Rest` always eventually restores `energy` back up to whatever
    /// `energy_capacity` currently allows (see
    /// `simulation_core::apply_tick_biology`'s Rest-restoration step),
    /// so momentary low `energy` can no longer kill on its own —
    /// [`infer_death_cause`] has no code path that still returns this
    /// variant. Kept, not deleted: removing an enum variant would break
    /// `Deserialize` on any already-persisted `Event::IndividualDied`
    /// data (checkpoints/chronicles written before this spec) and the
    /// observatory frontend's existing `DeathCause` union/narration
    /// (`web/observatory/src/lib/types.ts`,
    /// `web/observatory/src/components/NewsPanel.svelte`) still has a
    /// real historical case to render.
    Exhaustion,
    Injury,
    /// A fatal real `ecology::PredatorGrid` attack — Task N2.3
    /// (`SPEC-nature-predators-and-nightfall.md`), tagged from the real,
    /// direct attack fact itself
    /// (`IndividualSnapshot::recently_attacked_by_predator`), never
    /// inferred after the fact the way `Starvation`/`Exhaustion` are —
    /// see [`infer_death_cause`]'s doc comment for the exact priority
    /// this takes over `Injury`. Closes this session's very first
    /// corpse-retention design intention ("let dead individuals provide
    /// fear — depending on death/location — e.g. if killed by a
    /// predator... starvation/old age should have no such effect").
    Predation,
    /// A fatal `biology::apply_thirst_consequences` call — the thirst/
    /// drinking gap-closing task's own addition, tagged from the real,
    /// direct fact itself (`IndividualSnapshot::recently_dehydrated`),
    /// never inferred after the fact — see [`infer_death_cause`]'s doc
    /// comment for why this is a clean, unambiguous direct signal
    /// rather than the "two deficits, one ambiguous death" shape
    /// `energy_capacity`'s `Starvation` was built to eliminate: thirst
    /// drains `health` directly (the old, simpler, single-vital pattern
    /// hunger itself used before `energy_capacity` existed), but it's a
    /// structurally distinct vital from hunger/energy, so it never
    /// re-introduces that ambiguity.
    Dehydration,
    OldAge,
    Unknown,
}

/// One chronicle-detected milestone. Every variant is a plain fact
/// about something that already happened in the simulation — chronicle
/// records it, it never causes it (see `lib.rs`'s "Architectural
/// invariant" section). Variants carry the minimum data this scaffolding
/// task can justify; later tasks (D2.2 onward) are expected to extend
/// individual variants' fields as real detection logic needs them —
/// unlike `lib.rs`'s module list, this file is explicitly *not*
/// frozen against future edits.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Event {
    /// First successful hunt of a live `AnimalBiomass`/`Fish`
    /// `ResourceKind` while holding a qualifying tool (see
    /// `SPEC-discovery-and-chronicle.md` Success Criterion 2).
    ToolAssistedHuntSucceeded { individual: IndividualId, tick: u64 },
    /// `Ingest` of `ResourceKind::Carrion` — never requires a tool.
    ScavengedCarrion { individual: IndividualId, tick: u64 },
    /// A `Manipulate` action combined/shaped held or adjacent raw
    /// material objects via `materials::interactions`.
    CraftedObject { individual: IndividualId, tick: u64 },
    /// A signal/outcome association crossed the confidence threshold
    /// `communication::observe_signal_outcome` already computes.
    SignalOutcomeAssociationLearned { individual: IndividualId, tick: u64 },
    /// An individual repeatedly returned to the same foraging patch
    /// without ever driving it to exactly zero (Success Criterion 4).
    SustainableHarvestObserved { individual: IndividualId, tick: u64 },
    IndividualDied {
        individual: IndividualId,
        cause: DeathCause,
        tick: u64,
    },
    /// The population's classified era (per the future `era` module)
    /// changed. No era data yet — see this file's module-level doc
    /// comment on future extension.
    EraTransitioned { tick: u64 },
    /// The population replaced its default `"Region N Population"`
    /// label with a self-chosen one (Success Criterion 7). No name
    /// payload yet — see this file's module-level doc comment.
    PopulationNamed { tick: u64 },
    /// `social::election::ElectionState`'s formal, mechanically-
    /// effectful leader changed. A real fact this crate only records —
    /// it never reads `social::election` itself, and the caller
    /// (`region-node`) that reports this is the same caller that owns
    /// the real `ElectionState`; chronicle still never feeds anything
    /// back (see `lib.rs`'s "Architectural invariant" section and
    /// `social::election`'s own module doc for why the two leadership
    /// tallies are kept deliberately separate).
    LeadershipChanged {
        previous: Option<IndividualId>,
        new: Option<IndividualId>,
        reason: LeadershipChangeReason,
        tick: u64,
    },
    /// SPEC-colonization-and-migration.md Success Criterion 5: a real
    /// `migration` transaction finalised, and `individual` now lives in
    /// this region's population having arrived from `source_region`.
    /// Recorded directly by the caller that resolved the transaction
    /// (`region-node`, in its migration-destination path) — chronicle
    /// never reads `migration`/`consensus` state itself, the same
    /// invariant `LeadershipChanged` already keeps for `social::election`
    /// (see that variant's own doc comment).
    IndividualMigrated {
        individual: IndividualId,
        source_region: RegionId,
        tick: u64,
    },
    /// SPEC-migration-trade-and-contact.md Success Criterion 6: a real
    /// migration attempt's leader-mediated contact decision resolved —
    /// `friendly` (admitted plus a real resource exchange) or
    /// adversarial (a real injury inflicted). Recorded directly by the
    /// caller that made the decision (`region-node`'s `accept_migrant`)
    /// — chronicle never reads `social::contact` itself, the same
    /// invariant `LeadershipChanged`/`IndividualMigrated` already keep
    /// for `social::election`/the migration transaction (see those
    /// variants' own doc comments).
    ContactResolved {
        individual: IndividualId,
        friendly: bool,
        tick: u64,
    },
    /// `evolution::lifetime_conversion::convert_brain` ran for real on
    /// this individual, at its real age-milestone trigger (see
    /// `simulation_core::LIFETIME_BRAIN_CONVERSION_LIFESPAN_FRACTION`'s
    /// doc comment). `weights_transferred` mirrors `evolution::
    /// BrainConversionRecord`'s own field exactly — honest about what
    /// actually happened: `true` for the only case reachable in a
    /// `TabularBrain`-only live population (a real same-architecture
    /// snapshot/restore round trip, not an architecture change), would
    /// be `false` the moment a second live architecture ever makes a
    /// real cross-architecture conversion possible. Recorded directly
    /// by the caller (`region-node`) from the real `simulation_core::
    /// TickOutcome::brain_converted` fact — chronicle never reads
    /// `evolution` itself, the same invariant every other gameplay-
    /// sourced event here already keeps.
    BrainConverted {
        individual: IndividualId,
        weights_transferred: bool,
        tick: u64,
    },
    /// A thriving region, nearing its own carrying capacity, split off
    /// a cohort of its own living population and sent them to colonize
    /// another region in one coordinated departure — a group migration
    /// event, not individuals trickling out one at a time
    /// (`region-node`'s own `handle_migration_event`). `count` is how
    /// many individuals departed together; each one still produces its
    /// own real [`Event::IndividualMigrated`] at the destination once
    /// its own transaction finalises, exactly like any other migration
    /// — this event is the *additional* fact that they departed
    /// together, for the same reason, at the same tick, not a
    /// replacement for that per-individual fact (and not a list of
    /// which individuals, to keep this variant `Copy` like every other
    /// one here). Recorded directly by the source region-node the
    /// moment it decides to trigger the migration event, the same
    /// "caller records a direct fact" invariant every other
    /// gameplay-sourced event here keeps — chronicle never decides
    /// whether or where to send one.
    MigrationEventTriggered {
        source_region: RegionId,
        destination_region: RegionId,
        count: u32,
        tick: u64,
    },
}

/// Why [`Event::LeadershipChanged`] happened — mirrors
/// `social::election::ElectionOutcome`'s variants (minus the payload
/// each already carries on the `Event` itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LeadershipChangeReason {
    FirstElection,
    Rebellion,
    Succession,
    TermCompleted,
}

/// Configuration for one [`EventLog`].
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EventLogConfig {
    /// Maximum number of events remembered at once, per region.
    pub capacity: usize,
}

impl Default for EventLogConfig {
    fn default() -> Self {
        Self { capacity: 256 }
    }
}

/// Bounded, FIFO-eviction log of chronicle events for one region. One
/// instance exists per `RegionId` — the region itself is not stored in
/// the log or its records, exactly as `social::InteractionHistory`
/// does not store the individual it belongs to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EventLog {
    config: EventLogConfig,
    events: Vec<Event>,
}

impl EventLog {
    pub fn new(config: EventLogConfig) -> Self {
        assert!(config.capacity > 0, "event log capacity must be positive");
        Self {
            config,
            events: Vec::with_capacity(config.capacity),
        }
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Record one event. If already at capacity, the oldest
    /// (first-recorded) entry is evicted first, deterministically.
    pub fn record(&mut self, event: Event) {
        if self.events.len() >= self.config.capacity {
            self.events.remove(0);
        }
        self.events.push(event);
    }

    /// All currently-remembered events, oldest first.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn individual(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    #[test]
    fn a_fresh_log_is_empty() {
        let log = EventLog::new(EventLogConfig::default());
        assert!(log.is_empty());
        assert_eq!(log.len(), 0);
    }

    #[test]
    fn recording_an_event_is_retrievable() {
        let mut log = EventLog::new(EventLogConfig::default());
        log.record(Event::ScavengedCarrion {
            individual: individual(1),
            tick: 10,
        });
        assert_eq!(log.len(), 1);
        assert_eq!(
            log.events()[0],
            Event::ScavengedCarrion {
                individual: individual(1),
                tick: 10,
            }
        );
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_events() {
        let config = EventLogConfig { capacity: 5 };
        let mut log = EventLog::new(config);
        for n in 0..200 {
            log.record(Event::CraftedObject {
                individual: individual(n),
                tick: n,
            });
            assert!(
                log.len() <= config.capacity,
                "event log exceeded its configured capacity at tick {n}"
            );
        }
        assert_eq!(log.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_fifo_oldest_event_goes_first() {
        let config = EventLogConfig { capacity: 2 };
        let mut log = EventLog::new(config);
        log.record(Event::CraftedObject {
            individual: individual(1),
            tick: 10,
        });
        log.record(Event::CraftedObject {
            individual: individual(2),
            tick: 20,
        });
        // At capacity; a third record forces an eviction of the oldest.
        log.record(Event::CraftedObject {
            individual: individual(3),
            tick: 30,
        });

        let remaining: Vec<_> = log
            .events()
            .iter()
            .map(|e| match e {
                Event::CraftedObject { individual, .. } => individual.value(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(remaining, vec![2, 3], "oldest record should be evicted");
    }

    #[test]
    fn every_death_cause_is_constructible_and_distinguishable() {
        let causes = [
            DeathCause::Starvation,
            DeathCause::Exhaustion,
            DeathCause::Injury,
            DeathCause::Predation,
            DeathCause::OldAge,
            DeathCause::Unknown,
        ];
        for (i, a) in causes.iter().enumerate() {
            for (j, b) in causes.iter().enumerate() {
                assert_eq!(i == j, a == b, "DeathCause variants must be distinct");
            }
        }
    }

    #[test]
    fn logging_a_death_event_preserves_its_cause() {
        let mut log = EventLog::new(EventLogConfig::default());
        log.record(Event::IndividualDied {
            individual: individual(1),
            cause: DeathCause::Starvation,
            tick: 5,
        });
        match log.events()[0] {
            Event::IndividualDied { cause, .. } => assert_eq!(cause, DeathCause::Starvation),
            _ => panic!("expected IndividualDied"),
        }
    }

    // --- Task D2.2: real event detection ---

    use biology::{apply_metabolic_consequences, MetabolicConfig, Sex};

    /// A healthy, fully-quiet founder snapshot: alive, nothing notable
    /// happened this tick. Every dedicated test below starts from this
    /// baseline and flips exactly the one field it's testing, per the
    /// acceptance criterion that each event kind must fire on its real
    /// trigger and not otherwise.
    fn alive_snapshot(individual: IndividualId) -> IndividualSnapshot {
        IndividualSnapshot {
            individual,
            biology: BiologicalState::founder(Sex::Female),
            lifespan_ticks: 1_000_000.0,
            tool_assisted_hunt_succeeded: false,
            scavenged_carrion: false,
            crafted_object: false,
            strongest_signal_outcome_strength: None,
            recently_injured: false,
            recently_attacked_by_predator: false,
            recently_dehydrated: false,
        }
    }

    #[test]
    fn a_fully_quiet_snapshot_produces_no_events() {
        let snapshot = [alive_snapshot(individual(1))];
        assert!(detect_events(&snapshot, &HashMap::new(), 1).is_empty());
    }

    #[test]
    fn detect_events_is_a_pure_function_same_inputs_produce_the_same_output() {
        let snapshot = [IndividualSnapshot {
            tool_assisted_hunt_succeeded: true,
            ..alive_snapshot(individual(1))
        }];
        let mut death_ticks = HashMap::new();
        death_ticks.insert(individual(2), 42);

        let first = detect_events(&snapshot, &death_ticks, 42);
        let second = detect_events(&snapshot, &death_ticks, 42);
        assert_eq!(first, second, "identical inputs must produce identical output");
    }

    #[test]
    fn tool_assisted_hunt_succeeded_fires_only_when_that_flag_is_set() {
        let id = individual(1);
        let positive = [IndividualSnapshot {
            tool_assisted_hunt_succeeded: true,
            ..alive_snapshot(id)
        }];
        assert_eq!(
            detect_events(&positive, &HashMap::new(), 7),
            vec![Event::ToolAssistedHuntSucceeded {
                individual: id,
                tick: 7
            }]
        );

        // Adjacent-but-different conditions (every other milestone
        // flag true) must not also trigger this one.
        let negative = [IndividualSnapshot {
            scavenged_carrion: true,
            crafted_object: true,
            strongest_signal_outcome_strength: Some(1.0),
            ..alive_snapshot(id)
        }];
        assert!(!detect_events(&negative, &HashMap::new(), 7)
            .contains(&Event::ToolAssistedHuntSucceeded {
                individual: id,
                tick: 7
            }));
    }

    #[test]
    fn scavenged_carrion_fires_only_when_that_flag_is_set() {
        let id = individual(1);
        let positive = [IndividualSnapshot {
            scavenged_carrion: true,
            ..alive_snapshot(id)
        }];
        assert_eq!(
            detect_events(&positive, &HashMap::new(), 3),
            vec![Event::ScavengedCarrion {
                individual: id,
                tick: 3
            }]
        );

        let negative = [IndividualSnapshot {
            tool_assisted_hunt_succeeded: true,
            crafted_object: true,
            ..alive_snapshot(id)
        }];
        assert!(!detect_events(&negative, &HashMap::new(), 3)
            .contains(&Event::ScavengedCarrion {
                individual: id,
                tick: 3
            }));
    }

    #[test]
    fn crafted_object_fires_only_when_that_flag_is_set() {
        let id = individual(1);
        let positive = [IndividualSnapshot {
            crafted_object: true,
            ..alive_snapshot(id)
        }];
        assert_eq!(
            detect_events(&positive, &HashMap::new(), 9),
            vec![Event::CraftedObject {
                individual: id,
                tick: 9
            }]
        );

        let negative = [IndividualSnapshot {
            tool_assisted_hunt_succeeded: true,
            scavenged_carrion: true,
            ..alive_snapshot(id)
        }];
        assert!(!detect_events(&negative, &HashMap::new(), 9)
            .contains(&Event::CraftedObject {
                individual: id,
                tick: 9
            }));
    }

    #[test]
    fn signal_outcome_association_learned_fires_at_or_above_the_threshold_and_not_below() {
        let id = individual(1);

        let below = [IndividualSnapshot {
            strongest_signal_outcome_strength: Some(
                SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD - 0.01,
            ),
            ..alive_snapshot(id)
        }];
        assert!(detect_events(&below, &HashMap::new(), 4).is_empty());

        let at_threshold = [IndividualSnapshot {
            strongest_signal_outcome_strength: Some(SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD),
            ..alive_snapshot(id)
        }];
        assert_eq!(
            detect_events(&at_threshold, &HashMap::new(), 4),
            vec![Event::SignalOutcomeAssociationLearned {
                individual: id,
                tick: 4
            }]
        );

        let none_learned = [alive_snapshot(id)];
        assert!(detect_events(&none_learned, &HashMap::new(), 4).is_empty());
    }

    #[test]
    fn individual_died_fires_exactly_on_the_tick_death_ticks_records_and_not_before_or_after() {
        let id = individual(1);
        let mut dead = alive_snapshot(id);
        // A real mutator, not a fabricated struct value.
        dead.biology.adjust_health(-1.0).unwrap();
        assert!(!dead.biology.is_alive());

        let mut death_ticks = HashMap::new();
        death_ticks.insert(id, 10);

        assert!(
            !detect_events(&[dead], &death_ticks, 9)
                .iter()
                .any(|e| matches!(e, Event::IndividualDied { .. })),
            "must not fire before the tick death_ticks actually records"
        );

        let at_death = detect_events(&[dead], &death_ticks, 10);
        assert_eq!(at_death.len(), 1);
        assert!(matches!(
            at_death[0],
            Event::IndividualDied { individual, tick: 10, .. } if individual == id
        ));

        assert!(
            !detect_events(&[dead], &death_ticks, 11)
                .iter()
                .any(|e| matches!(e, Event::IndividualDied { .. })),
            "a corpse that merely continues to be dead on a later tick must not re-fire"
        );
    }

    #[test]
    fn a_non_fatal_injury_does_not_emit_individual_died() {
        let id = individual(1);
        let mut injured_but_alive = alive_snapshot(id);
        social::inflict_injury(&mut injured_but_alive.biology, 0.3).unwrap();
        injured_but_alive.recently_injured = true;
        assert!(
            injured_but_alive.biology.is_alive(),
            "0.3 injury on a full-health founder must not be fatal"
        );

        // Not in death_ticks at all — the real signal a caller would
        // actually have for a living individual.
        let events = detect_events(&[injured_but_alive], &HashMap::new(), 5);
        assert!(!events
            .iter()
            .any(|e| matches!(e, Event::IndividualDied { .. })));
    }

    #[test]
    fn infer_death_cause_old_age_is_deterministic_not_inferred() {
        let mut bio = BiologicalState::founder(Sex::Male);
        let lifespan = 100.0;
        bio.advance_age(lifespan, lifespan).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            bio.health(),
            1.0,
            "old age must leave health untouched — that's what makes this deterministic"
        );
        assert_eq!(
            infer_death_cause(&bio, lifespan, false, false, false),
            DeathCause::OldAge
        );
    }

    #[test]
    fn infer_death_cause_starvation_from_a_real_sustained_hunger_death() {
        let mut bio = BiologicalState::founder(Sex::Female);
        let config = MetabolicConfig::default();
        bio.adjust_hunger(1.0).unwrap();
        let mut ticks = 0;
        while bio.is_alive() && ticks < 5_000 {
            apply_metabolic_consequences(&mut bio, &config);
            ticks += 1;
        }
        assert!(!bio.is_alive(), "sustained max hunger must eventually kill");
        assert_eq!(
            bio.energy_capacity(),
            0.0,
            "the fatal event under this model is energy_capacity reaching zero"
        );
        assert_eq!(bio.health(), 1.0, "starvation must never touch health directly");
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, false, false),
            DeathCause::Starvation
        );
    }

    #[test]
    fn infer_death_cause_never_returns_exhaustion_sustained_zero_energy_no_longer_kills() {
        // SPEC-energy-and-nutrition.md retired `Exhaustion` as a
        // reachable death cause entirely (see that variant's own doc
        // comment): sustained zero energy, with hunger untouched, must
        // never flip `is_alive()` at all, so `infer_death_cause` is
        // never even reached for this individual — there is no live
        // code path left that can produce `DeathCause::Exhaustion`.
        let mut bio = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        bio.adjust_energy(-1.0).unwrap();
        for _ in 0..5_000 {
            apply_metabolic_consequences(&mut bio, &config);
        }
        assert!(
            bio.is_alive(),
            "sustained zero energy alone must never be fatal under this model"
        );
        assert_eq!(bio.energy_capacity(), 1.0);
    }

    #[test]
    fn infer_death_cause_is_starvation_even_with_hunger_and_zero_energy_both_present() {
        // The original motivation for `Unknown` — hunger and energy
        // both crossing their onsets at once — is now structurally
        // impossible to leave ambiguous: energy no longer has any
        // independent killing power, so even with energy forced to
        // zero alongside sustained max hunger, death is still
        // unambiguously `Starvation` once energy_capacity reaches zero.
        let mut bio = BiologicalState::founder(Sex::Female);
        let config = MetabolicConfig::default();
        bio.adjust_hunger(1.0).unwrap();
        bio.adjust_energy(-1.0).unwrap();
        let mut ticks = 0;
        while bio.is_alive() && ticks < 5_000 {
            apply_metabolic_consequences(&mut bio, &config);
            ticks += 1;
        }
        assert!(!bio.is_alive());
        assert_eq!(bio.energy_capacity(), 0.0);
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, false, false),
            DeathCause::Starvation,
            "no longer ambiguous: there is only one food-related threshold left to cross"
        );
    }

    #[test]
    fn infer_death_cause_is_unknown_when_health_hits_zero_with_no_known_mechanism_active() {
        let mut bio = BiologicalState::founder(Sex::Male);
        // A real mutator, but not one any live-today code path calls
        // under normal hunger/energy conditions — exercises the safety
        // net, not a reachable real scenario (see doc comment).
        bio.adjust_health(-1.0).unwrap();
        assert!(!bio.is_alive());
        let config = MetabolicConfig::default();
        assert!(bio.hunger() <= config.starvation_onset_hunger);
        assert!(bio.energy() >= config.exhaustion_onset_energy);
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, false, false),
            DeathCause::Unknown
        );
    }

    #[test]
    fn infer_death_cause_injury_from_a_real_fatal_inflict_injury_call() {
        let mut bio = BiologicalState::founder(Sex::Male);
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, true, false, false),
            DeathCause::Injury
        );
    }

    #[test]
    fn infer_death_cause_prefers_the_direct_injury_signal_over_the_indirect_metabolic_inference(
    ) {
        let mut bio = BiologicalState::founder(Sex::Male);
        // Also past the starvation onset, but the injury is the real,
        // direct signal that actually finished them off.
        bio.adjust_hunger(1.0).unwrap();
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, true, false, false),
            DeathCause::Injury
        );
    }

    // --- Task N2.3: DeathCause::Predation ---

    /// Acceptance criterion: "a fatal predator attack produces a real,
    /// correctly-tagged `DeathCause::Predation`, distinguishable from
    /// `Injury`/`Unknown`." A real fatal `social::inflict_injury` call
    /// (the exact same function a predator attack uses — see
    /// `simulation_core::apply_tick_predators`'s doc comment) with
    /// `recently_attacked_by_predator: true` and `recently_injured:
    /// false` must tag `Predation`, not `Injury` or `Unknown`.
    #[test]
    fn infer_death_cause_predation_from_a_real_fatal_predator_attack() {
        let mut bio = BiologicalState::founder(Sex::Female);
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, true, false),
            DeathCause::Predation
        );
    }

    /// `Predation` must win over `Injury` when (hypothetically) both
    /// direct signals are simultaneously true — see
    /// `infer_death_cause`'s doc comment for why this priority order is
    /// chosen, even though real `region-node` state cannot currently
    /// make both true on the same individual on the same tick.
    #[test]
    fn infer_death_cause_prefers_predation_over_injury_when_both_direct_signals_are_present() {
        let mut bio = BiologicalState::founder(Sex::Male);
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, true, true, false),
            DeathCause::Predation
        );
    }

    /// `Predation` must also win over the indirect metabolic inference
    /// — the same "direct signal beats indirect inference" discipline
    /// `infer_death_cause_prefers_the_direct_injury_signal_over_the_indirect_metabolic_inference`
    /// already proves for `Injury`.
    #[test]
    fn infer_death_cause_prefers_predation_over_the_indirect_metabolic_inference() {
        let mut bio = BiologicalState::founder(Sex::Female);
        bio.adjust_hunger(1.0).unwrap();
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, true, false),
            DeathCause::Predation
        );
    }

    /// `detect_events` end-to-end: a real `IndividualSnapshot` whose
    /// `recently_attacked_by_predator` is `true` at the moment of death
    /// must produce `Event::IndividualDied { cause: DeathCause::Predation,
    /// .. }` — not just `infer_death_cause` in isolation.
    #[test]
    fn detect_events_tags_a_fatal_predator_attack_as_predation_not_injury_or_unknown() {
        let id = individual(1);
        let mut dead = alive_snapshot(id);
        social::inflict_injury(&mut dead.biology, 1.0).unwrap();
        assert!(!dead.biology.is_alive());
        dead.recently_attacked_by_predator = true;

        let mut death_ticks = HashMap::new();
        death_ticks.insert(id, 5);

        let events = detect_events(&[dead], &death_ticks, 5);
        assert_eq!(events.len(), 1);
        match events[0] {
            Event::IndividualDied { cause, .. } => assert_eq!(cause, DeathCause::Predation),
            _ => panic!("expected IndividualDied"),
        }
    }

    // --- Thirst/drinking gap-closing task: DeathCause::Dehydration ---

    /// Acceptance criterion mirrored from `DeathCause::Predation`'s own:
    /// a real fatal `biology::apply_thirst_consequences` call, tagged
    /// with `recently_dehydrated: true` and the other two direct
    /// signals `false`, must tag `Dehydration`, not `Injury`/
    /// `Predation`/`Unknown`.
    #[test]
    fn infer_death_cause_dehydration_from_a_real_fatal_thirst_consequence_call() {
        let mut bio = BiologicalState::founder(Sex::Female);
        let config = biology::ThirstConfig::default();
        bio.adjust_thirst(1.0).unwrap();
        let mut fatal = false;
        for _ in 0..20_000 {
            fatal = biology::apply_thirst_consequences(&mut bio, &config);
            if fatal {
                break;
            }
        }
        assert!(fatal, "sustained maximum thirst must eventually be fatal");
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, false, true),
            DeathCause::Dehydration
        );
    }

    /// `Dehydration` must win over the indirect metabolic inference —
    /// the same "direct signal beats indirect inference" discipline
    /// already proven for `Injury`/`Predation`.
    #[test]
    fn infer_death_cause_prefers_dehydration_over_the_indirect_metabolic_inference() {
        let mut bio = BiologicalState::founder(Sex::Male);
        bio.adjust_hunger(1.0).unwrap();
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, false, false, true),
            DeathCause::Dehydration
        );
    }

    /// `Dehydration` must win over `Predation`/`Injury` when
    /// (hypothetically) multiple direct signals are simultaneously true
    /// — see `infer_death_cause`'s doc comment for why this priority
    /// order is chosen, even though real `region-node` state cannot
    /// currently make more than one of these true on the same
    /// individual on the same tick.
    #[test]
    fn infer_death_cause_prefers_dehydration_over_predation_and_injury_when_all_direct_signals_are_present(
    ) {
        let mut bio = BiologicalState::founder(Sex::Female);
        social::inflict_injury(&mut bio, 1.0).unwrap();
        assert!(!bio.is_alive());
        assert_eq!(
            infer_death_cause(&bio, 1_000_000.0, true, true, true),
            DeathCause::Dehydration
        );
    }

    /// `detect_events` end-to-end: a real `IndividualSnapshot` whose
    /// `recently_dehydrated` is `true` at the moment of death must
    /// produce `Event::IndividualDied { cause: DeathCause::Dehydration,
    /// .. }` — not just `infer_death_cause` in isolation.
    #[test]
    fn detect_events_tags_a_fatal_dehydration_as_dehydration_not_injury_or_unknown() {
        let id = individual(1);
        let mut dead = alive_snapshot(id);
        social::inflict_injury(&mut dead.biology, 1.0).unwrap();
        assert!(!dead.biology.is_alive());
        dead.recently_dehydrated = true;

        let mut death_ticks = HashMap::new();
        death_ticks.insert(id, 5);

        let events = detect_events(&[dead], &death_ticks, 5);
        assert_eq!(events.len(), 1);
        match events[0] {
            Event::IndividualDied { cause, .. } => assert_eq!(cause, DeathCause::Dehydration),
            _ => panic!("expected IndividualDied"),
        }
    }

    // --- Task D3.1: SustainableHarvestObserved detection ---

    fn non_depleting_visit(individual: IndividualId, patch: PatchId) -> HarvestVisit {
        HarvestVisit {
            individual,
            patch,
            drove_to_exactly_zero: false,
        }
    }

    fn depleting_visit(individual: IndividualId, patch: PatchId) -> HarvestVisit {
        HarvestVisit {
            individual,
            patch,
            drove_to_exactly_zero: true,
        }
    }

    #[test]
    fn a_sustained_non_depleting_revisit_pattern_produces_exactly_one_event() {
        let id = individual(1);
        let patch = PatchId::new(3, 4);
        let mut tracker = SustainableHarvestTracker::new();

        let mut emitted = Vec::new();
        // Visit the same patch many more times than the threshold — the
        // acceptance criterion is "exactly one event, not one per
        // revisit," so this must keep producing `None` after the first.
        for tick in 0..(SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 + 10) {
            if let Some(event) = tracker.record_visit(non_depleting_visit(id, patch), tick) {
                emitted.push(event);
            }
        }

        assert_eq!(
            emitted,
            vec![Event::SustainableHarvestObserved {
                individual: id,
                tick: SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 - 1,
            }],
            "a sustained non-depleting revisit pattern must emit exactly one event, on the tick \
             the threshold is first crossed"
        );
    }

    #[test]
    fn a_patch_driven_to_exactly_zero_never_produces_the_event() {
        let id = individual(1);
        let patch = PatchId::new(5, 5);
        let mut tracker = SustainableHarvestTracker::new();

        // Alternate non-depleting visits with a depleting one just
        // before the threshold would otherwise be reached, repeatedly —
        // the pattern should never cross the threshold because every
        // run gets reset.
        let mut emitted = Vec::new();
        for tick in 0..100u64 {
            let visit = if tick % (SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64) == 0 {
                depleting_visit(id, patch)
            } else {
                non_depleting_visit(id, patch)
            };
            if let Some(event) = tracker.record_visit(visit, tick) {
                emitted.push(event);
            }
        }

        assert!(
            emitted.is_empty(),
            "a patch regularly driven to exactly zero must never produce \
             SustainableHarvestObserved, got {emitted:?}"
        );
    }

    #[test]
    fn a_single_depleting_visit_resets_the_count_and_blocks_the_event() {
        let id = individual(1);
        let patch = PatchId::new(1, 1);
        let mut tracker = SustainableHarvestTracker::new();

        // One visit short of the threshold, non-depleting so far.
        for tick in 0..(SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 - 1) {
            assert_eq!(tracker.record_visit(non_depleting_visit(id, patch), tick), None);
        }
        // Then a depleting visit — must reset the run, not merely fail
        // to emit this one tick.
        assert_eq!(
            tracker.record_visit(
                depleting_visit(id, patch),
                SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 - 1
            ),
            None
        );
        // Revisit non-depletingly one fewer time than the threshold
        // again — if the reset had not happened, this would already be
        // at/above threshold and would incorrectly emit.
        for tick in 0..(SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 - 1) {
            assert_eq!(
                tracker.record_visit(
                    non_depleting_visit(id, patch),
                    SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 + tick
                ),
                None,
                "the count must have been reset by the depleting visit"
            );
        }
    }

    #[test]
    fn different_individuals_at_the_same_patch_do_not_share_a_count() {
        let a = individual(1);
        let b = individual(2);
        let patch = PatchId::new(2, 2);
        let mut tracker = SustainableHarvestTracker::new();

        // Each individually visits fewer times than the threshold —
        // neither alone should cross it, and their visits must not
        // combine into a shared count for the same patch.
        let visits_each = SUSTAINABLE_HARVEST_VISIT_THRESHOLD - 1;
        let mut emitted = Vec::new();
        for tick in 0..visits_each as u64 {
            if let Some(e) = tracker.record_visit(non_depleting_visit(a, patch), tick * 2) {
                emitted.push(e);
            }
            if let Some(e) = tracker.record_visit(non_depleting_visit(b, patch), tick * 2 + 1) {
                emitted.push(e);
            }
        }
        assert!(
            emitted.is_empty(),
            "two different individuals' visit counts to the same patch must not combine, got {emitted:?}"
        );
    }

    #[test]
    fn the_same_individual_at_different_patches_does_not_share_a_count() {
        let id = individual(1);
        let patch_a = PatchId::new(0, 0);
        let patch_b = PatchId::new(9, 9);
        let mut tracker = SustainableHarvestTracker::new();

        let visits_each = SUSTAINABLE_HARVEST_VISIT_THRESHOLD - 1;
        let mut emitted = Vec::new();
        for tick in 0..visits_each as u64 {
            if let Some(e) = tracker.record_visit(non_depleting_visit(id, patch_a), tick * 2) {
                emitted.push(e);
            }
            if let Some(e) = tracker.record_visit(non_depleting_visit(id, patch_b), tick * 2 + 1)
            {
                emitted.push(e);
            }
        }
        assert!(
            emitted.is_empty(),
            "the same individual's visit counts to two different patches must not combine, got {emitted:?}"
        );
    }

    #[test]
    fn a_fresh_run_after_a_reset_can_earn_the_event_again() {
        let id = individual(1);
        let patch = PatchId::new(7, 7);
        let mut tracker = SustainableHarvestTracker::new();

        // Earn it once.
        let mut first_run_emitted = None;
        for tick in 0..(SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64) {
            if let Some(e) = tracker.record_visit(non_depleting_visit(id, patch), tick) {
                first_run_emitted = Some(e);
            }
        }
        assert!(first_run_emitted.is_some());

        // Deplete it, breaking the run.
        tracker.record_visit(
            depleting_visit(id, patch),
            SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64,
        );

        // A fresh, genuinely sustained run afterward must be able to
        // earn the event again — it's new, real history, not a
        // leftover from the already-reported first run.
        let mut second_run_emitted = None;
        let base = SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64 + 1;
        for offset in 0..(SUSTAINABLE_HARVEST_VISIT_THRESHOLD as u64) {
            if let Some(e) = tracker.record_visit(non_depleting_visit(id, patch), base + offset) {
                second_run_emitted = Some(e);
            }
        }
        assert!(
            second_run_emitted.is_some(),
            "a fresh non-depleting run after a reset must be able to earn the event again"
        );
    }
}
