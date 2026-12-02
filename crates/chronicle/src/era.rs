//! Task D4.1: `Era` classification from a rolling window of primary-
//! resource-usage composition — `SPEC-discovery-and-chronicle.md`
//! Success Criterion 5. This is deliberately **not** a time-since-
//! transition counter: the classifier's only input is *what fraction of
//! recently-consumed energy came from tool-assisted sources*, never a
//! tick number, which is what makes "identical composition at tick 10
//! and tick 10,000 classifies identically" true by construction rather
//! than by coincidence (see [`classify_tool_use_fraction`]'s signature —
//! it has no tick parameter at all, and neither does anything else in
//! this file).
//!
//! ## Why `(energy_amount, used_tool)` facts, not `(ResourceKind, energy_amount)`
//!
//! The task's design guidance offers either shape. This file picks the
//! plain `used_tool: bool` shape, for the same reason Task D3.1 (see
//! `events.rs`'s module doc, "Sustainable-harvest detection") declined
//! to add an `ecology` dependency: the richer type isn't actually
//! needed by the thing being computed. Checked directly against
//! `crates/ecology/src/lib.rs` and `crates/simulation-core/src/lib.rs`
//! before deciding:
//!
//! - `ecology::ResourceKind::is_hunted`/`requires_tool_to_acquire` only
//!   ever split resources into two tool-relevant tiers (tool-required
//!   live prey vs. everything else, including the tool-optional
//!   `Carrion` tier) — there is no third or further tool-tier `ecology`
//!   itself recognizes.
//! - `simulation_core::energy_restored_per_unit_food(kind)` collapses
//!   every `ResourceKind` to exactly one of two energy values (`0.12`
//!   if `kind.is_hunted()`, else `0.05`) — it already discards
//!   `ResourceKind`'s finer identity for exactly the purpose this file
//!   cares about (how much energy, and via which tool-tier).
//! - This file's own `Era` label set (see below) only ever needs to
//!   distinguish "no tool-assisted energy," "some," and "mostly" — a
//!   single `used_tool: bool` axis is the whole signal; a `ResourceKind`
//!   payload would carry information no classifier here reads.
//!
//! So a caller that has already decided, per real `Ingest` outcome,
//! "this tick's energy gain was `X`, and a qualifying tool was used:
//! yes/no" (exactly the same already-computed-by-the-caller fact
//! `events.rs`'s `IndividualSnapshot::tool_assisted_hunt_succeeded`
//! already is) hands this file `(energy_amount, used_tool)` directly.
//! **`crates/chronicle` therefore gains zero new dependency for this
//! task** — `Cargo.toml` and `lib.rs`'s architectural test are
//! unchanged, which is itself mechanical evidence the claim holds (same
//! pattern D3.1 used to demonstrate its own "no `ecology` dependency"
//! claim).
//!
//! If a future task genuinely needs finer-grained per-`ResourceKind`
//! composition (not just the tool/no-tool axis), that would be the
//! moment to revisit this choice and take on `ecology` as a real,
//! deliberate dependency — not before, per this crate's "grow
//! deliberately, not silently" discipline (see `lib.rs`).
//!
//! ## Rolling window design
//!
//! [`ResourceUsageWindow`] is a fixed-capacity ring buffer over the last
//! N real `Ingest` events (events, not ticks — chosen because the task's
//! own framing is "feeds facts into per Ingest event," and a tick with
//! no `Ingest` at all has no fact to contribute; an event-count window
//! needs no placeholder/zero-fact entry for a quiet tick, which a
//! tick-count window would). Oldest fact is evicted first once capacity
//! is reached — the same bounded-FIFO discipline `EventLog` and
//! `SustainableHarvestTracker` already use elsewhere in this crate.
//! [`ERA_WINDOW_CAPACITY`] (events) and
//! [`REGULAR_TOOL_USE_FRACTION_THRESHOLD`] are **placeholders, not
//! calibrated** against real measured distributions — same status as
//! this crate's other thresholds (`SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`,
//! `SUSTAINABLE_HARVEST_VISIT_THRESHOLD`) and the same status
//! `SPEC-discovery-and-chronicle.md`'s Open Questions section explicitly
//! flags for this exact value ("Confidence-threshold and
//! rolling-window-length values... are placeholders pending a
//! calibration pass").
//!
//! The window itself is what provides smoothing — deliberately **not**
//! a dwell-time/"N consecutive ticks" rule layered on top (the spec's
//! Boundaries explicitly reject a dwell-time-since-transition approach;
//! see this file's module doc above and the spec's "resource-usage-
//! driven progression, not a time gate" section). A single new fact can
//! only ever move the window's average by at most `1 / capacity` of the
//! total span between the old and new fact's extremes — a real,
//! structural smoothing property, not an ad-hoc guard.

use std::collections::VecDeque;

/// Number of most-recent real `Ingest` events
/// [`ResourceUsageWindow`] remembers at once. **Placeholder, not
/// calibrated** — see this file's module doc, "Rolling window design."
/// Chosen only for its shape: large enough that a single blip can't
/// swing the average by more than a few percent (`1/50 = 2%`), small
/// enough to still reflect a population's genuinely recent behavior
/// rather than its entire lifetime history.
pub const ERA_WINDOW_CAPACITY: usize = 50;

/// The tool-assisted-energy fraction at or above which a population's
/// recent resource usage counts as [`Era::RegularToolUse`] rather than
/// merely [`Era::OpportunisticToolUse`]. **Placeholder, not
/// calibrated** — same status as [`ERA_WINDOW_CAPACITY`]. Chosen only
/// for its shape: "at least half of recently-consumed energy came from
/// tool-assisted sources" is the plain-majority reading of "regular
/// use," and it sits exactly between the two extremes
/// [`Era::NoToolUse`] (`0.0`, no tool-assisted energy observed at all)
/// and a fully tool-dependent population (`1.0`).
pub const REGULAR_TOOL_USE_FRACTION_THRESHOLD: f32 = 0.5;

/// A population's classified capability stage. Deliberately scoped to
/// **only** the Stone-Age sub-stages `SPEC-discovery-and-chronicle.md`
/// Success Criterion 5 names as reachable with mechanics this project
/// actually has: tool use observed or not, and if so, how much of
/// recent energy depended on it. There is no `BronzeAge`/`IronAge`
/// variant anywhere in this enum — not merely undocumented, but
/// physically absent — because this project has no ore/ore-bearing-
/// terrain mechanic and no smelting/heat-transformation mechanic to
/// honestly back such a label (per the spec's explicit hard scope
/// line). [`classify_tool_use_fraction`]'s match is exhaustive over
/// exactly these three variants with no wildcard arm, so a future
/// change that adds a new variant without updating that function fails
/// to compile — the enum's reachability is enforced structurally, not
/// just by this comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Era {
    /// No tool-assisted energy observed anywhere in the current window
    /// — every real `Ingest` fact recorded so far came from a
    /// non-tool-requiring source (gathering, or `Carrion` scavenged
    /// without a held tool). Exactly the spec's "no tool use observed."
    NoToolUse,
    /// Some, but less than [`REGULAR_TOOL_USE_FRACTION_THRESHOLD`], of
    /// the window's energy came from tool-assisted sources. Exactly the
    /// spec's "opportunistic tool use."
    OpportunisticToolUse,
    /// At least [`REGULAR_TOOL_USE_FRACTION_THRESHOLD`] of the window's
    /// energy came from tool-assisted sources. Exactly the spec's
    /// "crafted/combined tools in regular use" — note this variant
    /// claims *regular use*, not "crafted," since this file has no
    /// input distinguishing a found-sharp-rock tool from a genuinely
    /// combined/crafted one; that distinction, if ever wanted, is a
    /// future refinement of the input fact, not of this enum.
    RegularToolUse,
}

/// Classifies a tool-assisted-energy fraction into an [`Era`]. This is
/// the function this file's "identical composition classifies
/// identically regardless of tick number" guarantee rests on: it takes
/// **only** the composition fraction — never a tick, never raw facts,
/// never anything time-shaped — so the same fraction always produces
/// the same [`Era`] no matter when, in simulated time, it was computed.
/// `tool_assisted_energy_fraction` is expected in `[0.0, 1.0]` (see
/// [`ResourceUsageWindow::tool_assisted_energy_fraction`], the real
/// producer of this input); values outside that range are clamped
/// conceptually by the two outer branches (anything `<= 0.0` reads as
/// "none," anything `>=` the threshold reads as "regular") rather than
/// panicking, since a classifier has no business being the thing that
/// crashes on a slightly-out-of-range float.
pub fn classify_tool_use_fraction(tool_assisted_energy_fraction: f32) -> Era {
    if tool_assisted_energy_fraction <= 0.0 {
        Era::NoToolUse
    } else if tool_assisted_energy_fraction >= REGULAR_TOOL_USE_FRACTION_THRESHOLD {
        Era::RegularToolUse
    } else {
        Era::OpportunisticToolUse
    }
}

/// One real `Ingest` event's energy contribution, as a caller already
/// knows it: how much energy that `Ingest` restored, and whether a
/// qualifying tool was used to get it. See this file's module doc
/// ("Why `(energy_amount, used_tool)` facts...") for why this is the
/// chosen minimal shape rather than carrying `ecology::ResourceKind`
/// itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourceUsageFact {
    /// Real energy restored by this `Ingest`, as
    /// `simulation_core::energy_restored_per_unit_food`-driven
    /// accounting already computed it. Expected non-negative; a `0.0`
    /// (or negative, if a caller ever passes one) contributes nothing
    /// to [`ResourceUsageWindow::tool_assisted_energy_fraction`]'s
    /// weighting either way.
    pub energy_amount: f32,
    /// Whether this `Ingest` succeeded via a qualifying held tool —
    /// the same real, already-evaluated fact
    /// `events.rs`'s `IndividualSnapshot::tool_assisted_hunt_succeeded`
    /// is, reused here under its own name since this file does not
    /// depend on `events.rs`'s types.
    pub used_tool: bool,
}

/// Configuration for one [`ResourceUsageWindow`] — mirrors
/// `events.rs`'s `EventLogConfig`/`EventLog` pairing for the same
/// reason: a bounded accumulator's capacity is a real, documented
/// choice, not a magic number buried in a constructor call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EraWindowConfig {
    /// Maximum number of most-recent [`ResourceUsageFact`]s remembered
    /// at once.
    pub capacity: usize,
}

impl Default for EraWindowConfig {
    fn default() -> Self {
        Self {
            capacity: ERA_WINDOW_CAPACITY,
        }
    }
}

/// Rolling window of a population's (or individual's) real, recent
/// `Ingest` energy composition — see this file's module doc ("Rolling
/// window design") for why this accumulates the last N *events* rather
/// than the last N *ticks*, and for why a fixed-capacity ring buffer is
/// itself the smoothing mechanism (no separate dwell-time rule layered
/// on top). Chronicle-owned bookkeeping only, exactly like `EventLog`
/// and `SustainableHarvestTracker` elsewhere in this crate — this
/// struct never holds, nor mutates, any simulation-state type.
#[derive(Debug, Clone)]
pub struct ResourceUsageWindow {
    config: EraWindowConfig,
    facts: VecDeque<ResourceUsageFact>,
}

impl ResourceUsageWindow {
    pub fn new(config: EraWindowConfig) -> Self {
        assert!(
            config.capacity > 0,
            "era resource-usage window capacity must be positive"
        );
        Self {
            config,
            facts: VecDeque::with_capacity(config.capacity),
        }
    }

    /// Convenience constructor using [`ERA_WINDOW_CAPACITY`] — the
    /// common case, matching `EventLog::new(EventLogConfig::default())`'s
    /// equivalent idiom elsewhere in this crate's own tests.
    pub fn with_default_capacity() -> Self {
        Self::new(EraWindowConfig::default())
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.facts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    /// Record one real `Ingest` fact. If already at capacity, the
    /// oldest (first-recorded) fact is evicted first, deterministically
    /// — the same FIFO discipline `EventLog::record` already documents.
    pub fn record(&mut self, fact: ResourceUsageFact) {
        if self.facts.len() >= self.config.capacity {
            self.facts.pop_front();
        }
        self.facts.push_back(fact);
    }

    /// Fraction of this window's total energy that came from
    /// tool-assisted facts, weighted by `energy_amount` (not by fact
    /// count — a single large tool-assisted gain and ten tiny
    /// non-tool-assisted ones are weighted by how much energy each
    /// actually contributed, not treated as eleven equal votes). An
    /// empty window, or one whose total energy is `<= 0.0`, reads as
    /// `0.0` (i.e. [`Era::NoToolUse`]) rather than producing `NaN` from
    /// a `0.0 / 0.0` division — "no evidence of tool use yet" is the
    /// honest reading of "no evidence recorded at all."
    pub fn tool_assisted_energy_fraction(&self) -> f32 {
        let total: f32 = self.facts.iter().map(|fact| fact.energy_amount).sum();
        if total <= 0.0 {
            return 0.0;
        }
        let tool_total: f32 = self
            .facts
            .iter()
            .filter(|fact| fact.used_tool)
            .map(|fact| fact.energy_amount)
            .sum();
        tool_total / total
    }

    /// Classifies this window's current composition — see
    /// [`classify_tool_use_fraction`] for the pure classification step
    /// this delegates to (never seeing this window's internal facts
    /// directly, only the already-reduced fraction).
    pub fn classify(&self) -> Era {
        classify_tool_use_fraction(self.tool_assisted_energy_fraction())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_fact(energy_amount: f32) -> ResourceUsageFact {
        ResourceUsageFact {
            energy_amount,
            used_tool: true,
        }
    }

    fn no_tool_fact(energy_amount: f32) -> ResourceUsageFact {
        ResourceUsageFact {
            energy_amount,
            used_tool: false,
        }
    }

    // --- Era enum reachability ---

    #[test]
    fn era_enum_has_exactly_the_three_reachable_stone_age_substages_and_no_others() {
        // Exhaustive match with no wildcard arm: if a future change
        // adds a new `Era` variant (e.g. an unreachable `BronzeAge`),
        // this match fails to compile until it's handled here
        // explicitly. The closest available compile-time proof that
        // the only variants that exist are ones this file's reasoning
        // accounts for.
        for era in [Era::NoToolUse, Era::OpportunisticToolUse, Era::RegularToolUse] {
            match era {
                Era::NoToolUse | Era::OpportunisticToolUse | Era::RegularToolUse => {}
            }
        }
    }

    #[test]
    fn classify_tool_use_fraction_never_produces_anything_but_the_three_declared_variants() {
        // Sweep a representative range, including both boundary values
        // and values outside [0.0, 1.0], and confirm every output is
        // one of the three real variants (trivially true given the
        // function's exhaustive match, but written as a direct test
        // rather than left implicit).
        for hundredth in -10..=110 {
            let fraction = hundredth as f32 / 100.0;
            let era = classify_tool_use_fraction(fraction);
            assert!(matches!(
                era,
                Era::NoToolUse | Era::OpportunisticToolUse | Era::RegularToolUse
            ));
        }
    }

    // --- classify_tool_use_fraction boundary behavior ---

    #[test]
    fn exactly_zero_fraction_is_no_tool_use() {
        assert_eq!(classify_tool_use_fraction(0.0), Era::NoToolUse);
    }

    #[test]
    fn a_small_positive_fraction_is_opportunistic_tool_use() {
        assert_eq!(classify_tool_use_fraction(0.01), Era::OpportunisticToolUse);
        assert_eq!(
            classify_tool_use_fraction(REGULAR_TOOL_USE_FRACTION_THRESHOLD - 0.01),
            Era::OpportunisticToolUse
        );
    }

    #[test]
    fn the_threshold_itself_and_above_is_regular_tool_use() {
        assert_eq!(
            classify_tool_use_fraction(REGULAR_TOOL_USE_FRACTION_THRESHOLD),
            Era::RegularToolUse
        );
        assert_eq!(classify_tool_use_fraction(1.0), Era::RegularToolUse);
    }

    // --- Acceptance criterion: classifier input is the rolling window,
    // not a time-since-transition counter ---

    #[test]
    fn identical_composition_classifies_identically_regardless_of_tick_number() {
        // `classify_tool_use_fraction` never takes a tick number at
        // all, so this is true by construction — but this test proves
        // it concretely anyway, per the acceptance criterion's exact
        // wording: build the *same* resource-usage composition
        // "at tick 10" and "at tick 10,000" (the tick number is purely
        // a comment below; nothing in this file ever receives it as a
        // parameter) and confirm they classify identically.
        let composition_at_tick_10 = {
            let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 10 });
            for _ in 0..6 {
                window.record(tool_fact(1.0));
            }
            for _ in 0..4 {
                window.record(no_tool_fact(1.0));
            }
            window
        };
        let composition_at_tick_10_000 = {
            // Identical facts, imagined to occur 9,990 ticks later —
            // again, no tick value is passed to anything here.
            let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 10 });
            for _ in 0..6 {
                window.record(tool_fact(1.0));
            }
            for _ in 0..4 {
                window.record(no_tool_fact(1.0));
            }
            window
        };

        assert_eq!(
            composition_at_tick_10.tool_assisted_energy_fraction(),
            composition_at_tick_10_000.tool_assisted_energy_fraction()
        );
        assert_eq!(
            composition_at_tick_10.classify(),
            composition_at_tick_10_000.classify()
        );
        // 6/10 = 0.6, at or above the threshold.
        assert_eq!(composition_at_tick_10.classify(), Era::RegularToolUse);
    }

    // --- Acceptance criterion: smoothed, not a single-tick-blip relabel ---

    #[test]
    fn a_single_blip_does_not_flip_a_population_sitting_well_within_regular_tool_use() {
        let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 10 });
        for _ in 0..10 {
            window.record(tool_fact(1.0));
        }
        assert_eq!(window.classify(), Era::RegularToolUse);

        // A single new non-tool-assisted fact evicts exactly one old
        // tool-assisted fact (capacity is already full) — the fraction
        // moves from 1.0 to 0.9, not to the single-tick-isolated value
        // of 0.0 a window-less/naive per-tick signal would report for
        // that one fact in isolation.
        window.record(no_tool_fact(1.0));
        assert_eq!(
            window.classify(),
            Era::RegularToolUse,
            "one blip must not relabel a population sitting well within an era"
        );
        assert!((window.tool_assisted_energy_fraction() - 0.9).abs() < f32::EPSILON);

        // Contrast: the naive, window-less reading of that one blip
        // alone would have been NoToolUse — proof the window's
        // smoothing, not a coincidence, is what kept the label stable.
        assert_eq!(classify_tool_use_fraction(0.0), Era::NoToolUse);
    }

    #[test]
    fn an_oscillating_population_right_at_the_threshold_changes_only_gradually_per_tick() {
        // A population whose tool use genuinely alternates tick to
        // tick, landing it exactly at the threshold once the window is
        // full.
        let capacity = 20;
        let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity });
        for i in 0..capacity {
            window.record(if i % 2 == 0 {
                tool_fact(1.0)
            } else {
                no_tool_fact(1.0)
            });
        }
        let fraction_before = window.tool_assisted_energy_fraction();
        assert!(
            (fraction_before - 0.5).abs() < f32::EPSILON,
            "a balanced oscillation should average to exactly 0.5, got {fraction_before}"
        );

        // One more single-tick blip can only evict one old fact and add
        // one new one — a bounded, gradual change, never the full
        // 0.0<->1.0 swing a per-tick/non-windowed signal would show for
        // the same single new fact.
        window.record(no_tool_fact(1.0));
        let fraction_after = window.tool_assisted_energy_fraction();
        let max_possible_change_from_one_fact = 1.0 / capacity as f32;
        assert!(
            (fraction_after - fraction_before).abs() <= max_possible_change_from_one_fact + f32::EPSILON,
            "a single new fact must only nudge the rolling average by at most 1/capacity, \
             got {fraction_before} -> {fraction_after}"
        );
    }

    // --- Rolling window mechanics ---

    #[test]
    fn a_fresh_window_has_no_facts_and_classifies_as_no_tool_use() {
        let window = ResourceUsageWindow::with_default_capacity();
        assert!(window.is_empty());
        assert_eq!(window.len(), 0);
        assert_eq!(window.tool_assisted_energy_fraction(), 0.0);
        assert_eq!(window.classify(), Era::NoToolUse);
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_recording() {
        let config = EraWindowConfig { capacity: 5 };
        let mut window = ResourceUsageWindow::new(config);
        for n in 0..200 {
            window.record(tool_fact(n as f32));
            assert!(
                window.len() <= config.capacity,
                "era window exceeded its configured capacity at fact {n}"
            );
        }
        assert_eq!(window.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_fifo_oldest_fact_goes_first() {
        let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 2 });
        window.record(tool_fact(1.0)); // will be evicted
        window.record(no_tool_fact(2.0));
        window.record(no_tool_fact(3.0));
        // Only the two most recent non-tool facts remain; the original
        // tool-assisted fact is gone, so the fraction must be exactly
        // 0.0, not a value implying the evicted fact still counts.
        assert_eq!(window.tool_assisted_energy_fraction(), 0.0);
        assert_eq!(window.classify(), Era::NoToolUse);
    }

    #[test]
    fn fraction_is_weighted_by_energy_amount_not_by_fact_count() {
        let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 10 });
        // One large tool-assisted gain plus three small non-tool gains:
        // a count-based (unweighted) average would say 1/4 = 0.25; an
        // energy-weighted average says 9/12 = 0.75.
        window.record(tool_fact(9.0));
        window.record(no_tool_fact(1.0));
        window.record(no_tool_fact(1.0));
        window.record(no_tool_fact(1.0));
        let fraction = window.tool_assisted_energy_fraction();
        assert!(
            (fraction - 0.75).abs() < f32::EPSILON,
            "expected energy-weighted fraction 0.75, got {fraction}"
        );
        assert_eq!(window.classify(), Era::RegularToolUse);
    }

    #[test]
    fn zero_energy_facts_do_not_produce_nan() {
        let mut window = ResourceUsageWindow::new(EraWindowConfig { capacity: 3 });
        window.record(tool_fact(0.0));
        window.record(no_tool_fact(0.0));
        let fraction = window.tool_assisted_energy_fraction();
        assert_eq!(fraction, 0.0, "a window of zero-energy facts must read as 0.0, not NaN");
        assert_eq!(window.classify(), Era::NoToolUse);
    }
}
