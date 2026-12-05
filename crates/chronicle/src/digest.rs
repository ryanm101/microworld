//! Task D6.1: periodic digest aggregation —
//! `SPEC-discovery-and-chronicle.md` Success Criterion 8. A [`Digest`]
//! bundles the Observer's narration (`narrator.rs`) plus the subset of
//! an [`EventLog`]'s events that fall within one of four fixed tick
//! windows (daily/weekly/monthly/yearly, per this project's existing
//! 1-tick≈10-minute convention), along with the already-computed [`Era`]
//! and [`PopulationLabel`] a caller hands in. Like every other function
//! in this crate, [`generate_digest`] is pure: the same
//! `(period, tick, era, dynamics, population_label, events)` always
//! produces the same [`Digest`], with no hidden state — it does not
//! itself compute era/dynamics/population-label (that rolling-window
//! classification work belongs to `era.rs`/`character.rs`/`naming.rs`
//! and, eventually, a region-node-side caller that actually drives those
//! classifiers tick to tick), it only aggregates already-computed
//! snapshots for one reporting window.
//!
//! ## Tick-count constants, not magic numbers
//!
//! [`DAILY_TICKS`], [`WEEKLY_TICKS`], [`MONTHLY_TICKS`], and
//! [`YEARLY_TICKS`] are named per the task's own acceptance criterion
//! ("tick-count constants for each period are named constants, not
//! magic numbers repeated across call sites") — `144`/`1_008`/`4_320`/
//! `52_560` ticks at this project's existing 1-tick≈10-minute convention
//! (`SPEC-discovery-and-chronicle.md`'s own stated values: a day is
//! `144 * 10` minutes `= 1_440` minutes `= 24` hours; a week is `7` of
//! those; a (30-day) month is `30` of those; a (365-day) year is `365`
//! of those). [`Period::tick_window`] is the single place that maps a
//! [`Period`] to its constant — every other place in this file (and any
//! future caller) goes through that method rather than repeating a
//! literal.
//!
//! ## Filtering events by tick window
//!
//! [`EventLog`] (see `events.rs`) exposes only `events()` — "all
//! currently-remembered events," not a "since tick X" accessor — so
//! [`generate_digest`] filters for itself: every [`Event`] variant
//! carries its own `tick: u64` field (see `events.rs`'s `Event` enum),
//! extracted here by [`event_tick`]'s exhaustive match (no wildcard arm,
//! so a future variant without a `tick` field fails to compile here
//! rather than silently falling through). An event at tick `t` is
//! included in a digest generated `for` tick `tick` over `period` if
//! `tick.saturating_sub(period.tick_window()) <= t <= tick` — a closed
//! interval of exactly `period.tick_window() + 1` ticks ending at and
//! including the current tick, using `saturating_sub` so a digest
//! requested before a full window's worth of ticks have elapsed (e.g.
//! `tick = 10` for a `Daily` digest) does not panic or wrap, it simply
//! includes everything back to tick `0`. This mirrors `era.rs`'s/
//! `naming.rs`'s established pattern of a bounded window a caller
//! constructs facts into — here the "window" is a tick range filtered
//! out of an already-populated log, rather than a ring buffer, since
//! `EventLog` is the thing that already owns the bounded history.
//!
//! ## Why `generate_digest` doesn't deduplicate or re-derive era/dynamics
//!
//! Per the task's design guidance ("don't rebuild era/dynamics
//! computation here — this task takes already-computed `Era`/
//! `SocialDynamics`/`PopulationLabel` as input"): a real region-node-side
//! caller is expected to run the rolling-window classifiers
//! (`era::ResourceUsageWindow`, a social-dynamics accumulator, and
//! `naming::SelfNamingWindow`) continuously and hand this function
//! whatever their *current* snapshot is at the moment a digest is
//! requested — exactly the same "caller already knows the answer, don't
//! re-derive it" discipline `events.rs`'s and `character.rs`'s module
//! docs already establish for their own inputs. That caller-side wiring
//! is explicitly out of scope for this task (D6.2, `observatory-api`, is
//! the next task that would actually drive this function from live
//! state).

use crate::era::Era;
use crate::events::{Event, EventLog};
use crate::naming::PopulationLabel;
use crate::narrator::{self, Narration};
use crate::character::SocialDynamics;

/// Number of ticks in one `daily` digest period at this project's
/// existing 1-tick≈10-minute convention: `144 * 10 minutes = 1,440
/// minutes = 24 hours`.
pub const DAILY_TICKS: u64 = 144;

/// Number of ticks in one `weekly` digest period: seven [`DAILY_TICKS`].
pub const WEEKLY_TICKS: u64 = 1_008;

/// Number of ticks in one `monthly` digest period: a 30-day month's
/// worth of [`DAILY_TICKS`] — `≈4,320` per
/// `SPEC-discovery-and-chronicle.md`'s own stated value.
pub const MONTHLY_TICKS: u64 = 4_320;

/// Number of ticks in one `yearly` digest period: a 365-day year's
/// worth of [`DAILY_TICKS`] — `≈52,560` per
/// `SPEC-discovery-and-chronicle.md`'s own stated value.
pub const YEARLY_TICKS: u64 = 52_560;

/// One of the four reporting periods `SPEC-discovery-and-chronicle.md`
/// Success Criterion 8 names. See [`Period::tick_window`] for the named
/// constant each variant maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Period {
    /// The named tick-count constant for this period — the single place
    /// in this file (and any future caller) that maps a [`Period`] to a
    /// tick count, so no call site ever repeats the literal `144`/
    /// `1_008`/`4_320`/`52_560` itself (this task's own acceptance
    /// criterion).
    pub fn tick_window(self) -> u64 {
        match self {
            Period::Daily => DAILY_TICKS,
            Period::Weekly => WEEKLY_TICKS,
            Period::Monthly => MONTHLY_TICKS,
            Period::Yearly => YEARLY_TICKS,
        }
    }
}

/// Extracts the `tick` field every [`Event`] variant carries (see
/// `events.rs`'s `Event` enum) — exhaustive, no wildcard arm, so a
/// future variant added without a `tick` field fails to compile here
/// rather than silently being treated as tick `0`.
fn event_tick(event: &Event) -> u64 {
    match event {
        Event::ToolAssistedHuntSucceeded { tick, .. }
        | Event::ScavengedCarrion { tick, .. }
        | Event::CraftedObject { tick, .. }
        | Event::SignalOutcomeAssociationLearned { tick, .. }
        | Event::SustainableHarvestObserved { tick, .. }
        | Event::IndividualDied { tick, .. }
        | Event::EraTransitioned { tick }
        | Event::PopulationNamed { tick } => *tick,
        Event::LeadershipChanged { tick, .. } => *tick,
        Event::IndividualMigrated { tick, .. } => *tick,
        Event::ContactResolved { tick, .. } => *tick,
        Event::BrainConverted { tick, .. } => *tick,
        Event::MigrationEventTriggered { tick, .. } => *tick,
    }
}

/// One periodic report: the Observer's narration plus the event
/// highlights that fed it, bundled with the already-computed era and
/// population label a caller is reporting for. Plain public fields
/// throughout (per this task's design guidance) so a later API consumer
/// (`observatory-api`, Task D6.2 — not built by this task) can serialize
/// this wholesale to JSON without any exotic shape to unpack first.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Digest {
    pub period: Period,
    pub era: Era,
    pub population_label: PopulationLabel,
    /// The raw [`SocialDynamics`] snapshot this digest's
    /// `narration.dynamics_sentence` was built from — stored verbatim,
    /// not recomputed. `generate_digest` already receives a
    /// `SocialDynamics` as a parameter (to hand to `narrator::narrate`);
    /// this field just also keeps that same value on the returned
    /// struct, so a caller/UI that wants the numbers behind the prose
    /// (`cooperation_rate`/`aggression_rate`/`resource_inequality`/
    /// `total_interactions`) doesn't have to re-derive or duplicate-fetch
    /// them from elsewhere — before this field existed, a `Digest` on its
    /// own exposed only the English sentences, never the numbers that
    /// produced them.
    pub dynamics: SocialDynamics,
    pub narration: Narration,
    pub highlighted_events: Vec<Event>,
}

/// Generates one [`Digest`] for `period`, as of `tick`, from the
/// already-computed `era`/`dynamics`/`population_label` snapshot and a
/// region's real `events` log. Pure given its inputs — same discipline
/// as `events::detect_events` (see this file's module doc, "Why
/// `generate_digest` doesn't deduplicate or re-derive era/dynamics").
///
/// `events` is filtered to exactly the events whose own `tick` falls
/// within `period.tick_window()` ticks before (and including) `tick` —
/// see this file's module doc, "Filtering events by tick window." The
/// filtered events are both stored as `highlighted_events` and passed to
/// `narrator::narrate`, so `Digest::narration.events_sentence` and
/// `Digest::highlighted_events` always agree about what happened this
/// period.
pub fn generate_digest(
    period: Period,
    tick: u64,
    era: Era,
    dynamics: SocialDynamics,
    population_label: PopulationLabel,
    events: &EventLog,
) -> Digest {
    let earliest_included_tick = tick.saturating_sub(period.tick_window());
    let highlighted_events: Vec<Event> = events
        .events()
        .iter()
        .filter(|event| {
            let t = event_tick(event);
            t >= earliest_included_tick && t <= tick
        })
        .copied()
        .collect();
    let narration = narrator::narrate(era, dynamics, &highlighted_events);
    Digest {
        period,
        era,
        population_label,
        dynamics,
        narration,
        highlighted_events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventLogConfig;
    use identifiers::{IndividualId, RegionId};

    fn individual(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    fn dynamics(cooperation_rate: f32, aggression_rate: f32, resource_inequality: f32) -> SocialDynamics {
        SocialDynamics {
            cooperation_rate,
            aggression_rate,
            resource_inequality,
            // Nonzero so these tests exercise the rate-threshold
            // narration branches they were written for, not the
            // newer zero-interactions "never recorded" branch — this
            // helper's callers supply a real rate, implying real
            // interactions occurred.
            total_interactions: 1,
        }
    }

    fn crafted_at(tick: u64) -> Event {
        Event::CraftedObject {
            individual: individual(1),
            tick,
        }
    }

    fn scavenged_at(tick: u64) -> Event {
        Event::ScavengedCarrion {
            individual: individual(2),
            tick,
        }
    }

    // --- Tick-count constants are named, not magic numbers (acceptance
    // criterion 2) ---

    #[test]
    fn tick_window_returns_the_named_constant_for_each_period() {
        assert_eq!(Period::Daily.tick_window(), DAILY_TICKS);
        assert_eq!(Period::Weekly.tick_window(), WEEKLY_TICKS);
        assert_eq!(Period::Monthly.tick_window(), MONTHLY_TICKS);
        assert_eq!(Period::Yearly.tick_window(), YEARLY_TICKS);
    }

    #[test]
    fn tick_count_constants_match_the_specs_stated_values() {
        assert_eq!(DAILY_TICKS, 144);
        assert_eq!(WEEKLY_TICKS, 1_008);
        assert_eq!(MONTHLY_TICKS, 4_320);
        assert_eq!(YEARLY_TICKS, 52_560);
    }

    // --- Digest generation per period, exact-string testable per
    // narrator.rs's pattern (acceptance criterion 1) ---

    #[test]
    fn daily_digest_includes_only_events_within_the_daily_window() {
        let period = Period::Daily;
        let tick = 1_000;
        let earliest_included = tick - DAILY_TICKS;

        let mut log = EventLog::new(EventLogConfig::default());
        let too_old = crafted_at(earliest_included - 1); // excluded
        let at_boundary = crafted_at(earliest_included); // included
        let recent = scavenged_at(tick); // included
        log.record(too_old);
        log.record(at_boundary);
        log.record(recent);

        let era = Era::RegularToolUse;
        let dyn_facts = dynamics(0.9, 0.1, 0.2);
        let label = PopulationLabel::Default(RegionId::new(1));

        let digest = generate_digest(period, tick, era, dyn_facts, label.clone(), &log);

        assert_eq!(digest.period, period);
        assert_eq!(digest.era, era);
        assert_eq!(digest.population_label, label);
        assert_eq!(digest.highlighted_events, vec![at_boundary, recent]);
        assert_eq!(
            digest.narration,
            narrator::narrate(era, dyn_facts, &[at_boundary, recent])
        );
        assert_eq!(
            digest.narration.events_sentence,
            "Notable recent events: an individual crafted a tool; an individual scavenged carrion."
        );
    }

    #[test]
    fn weekly_digest_includes_only_events_within_the_weekly_window() {
        let period = Period::Weekly;
        let tick = 5_000;
        let earliest_included = tick - WEEKLY_TICKS;

        let mut log = EventLog::new(EventLogConfig::default());
        let too_old = crafted_at(earliest_included - 1);
        let at_boundary = crafted_at(earliest_included);
        let recent = scavenged_at(tick);
        log.record(too_old);
        log.record(at_boundary);
        log.record(recent);

        let era = Era::OpportunisticToolUse;
        let dyn_facts = dynamics(0.4, 0.4, 0.4);
        let label = PopulationLabel::SelfChosen("S3-S7-S1".to_string());

        let digest = generate_digest(period, tick, era, dyn_facts, label.clone(), &log);

        assert_eq!(digest.period, period);
        assert_eq!(digest.population_label, label);
        assert_eq!(digest.highlighted_events, vec![at_boundary, recent]);
        assert_eq!(
            digest.narration,
            narrator::narrate(era, dyn_facts, &[at_boundary, recent])
        );
        assert_eq!(
            digest.narration.events_sentence,
            "Notable recent events: an individual crafted a tool; an individual scavenged carrion."
        );
    }

    #[test]
    fn monthly_digest_includes_only_events_within_the_monthly_window() {
        let period = Period::Monthly;
        let tick = 10_000;
        let earliest_included = tick - MONTHLY_TICKS;

        let mut log = EventLog::new(EventLogConfig::default());
        let too_old = crafted_at(earliest_included - 1);
        let at_boundary = crafted_at(earliest_included);
        let recent = scavenged_at(tick);
        log.record(too_old);
        log.record(at_boundary);
        log.record(recent);

        let era = Era::NoToolUse;
        let dyn_facts = dynamics(0.1, 0.1, 0.1);
        let label = PopulationLabel::Default(RegionId::new(2));

        let digest = generate_digest(period, tick, era, dyn_facts, label.clone(), &log);

        assert_eq!(digest.highlighted_events, vec![at_boundary, recent]);
        assert_eq!(
            digest.narration,
            narrator::narrate(era, dyn_facts, &[at_boundary, recent])
        );
        assert_eq!(
            digest.narration.era_sentence,
            "No tool use has been observed."
        );
    }

    #[test]
    fn yearly_digest_includes_only_events_within_the_yearly_window() {
        let period = Period::Yearly;
        let tick = 100_000;
        let earliest_included = tick - YEARLY_TICKS;

        let mut log = EventLog::new(EventLogConfig::default());
        let too_old = crafted_at(earliest_included - 1);
        let at_boundary = crafted_at(earliest_included);
        let recent = scavenged_at(tick);
        log.record(too_old);
        log.record(at_boundary);
        log.record(recent);

        let era = Era::RegularToolUse;
        let dyn_facts = dynamics(0.9, 0.9, 0.9);
        let label = PopulationLabel::Default(RegionId::new(3));

        let digest = generate_digest(period, tick, era, dyn_facts, label.clone(), &log);

        assert_eq!(digest.highlighted_events, vec![at_boundary, recent]);
        assert_eq!(
            digest.narration,
            narrator::narrate(era, dyn_facts, &[at_boundary, recent])
        );
        assert_eq!(
            digest.narration.dynamics_sentence,
            "Resource sharing among individuals is common. Reports of aggression are common. \
             Resources are held unevenly across the population."
        );
    }

    // --- Edge cases ---

    #[test]
    fn a_tick_before_a_full_window_has_elapsed_does_not_panic_and_includes_everything_back_to_zero()
    {
        let period = Period::Yearly;
        let tick = 10; // far less than YEARLY_TICKS
        let mut log = EventLog::new(EventLogConfig::default());
        let early = crafted_at(0);
        log.record(early);

        let era = Era::NoToolUse;
        let dyn_facts = dynamics(0.0, 0.0, 0.0);
        let label = PopulationLabel::Default(RegionId::new(0));

        let digest = generate_digest(period, tick, era, dyn_facts, label, &log);
        assert_eq!(digest.highlighted_events, vec![early]);
    }

    #[test]
    fn an_event_strictly_newer_than_the_requested_tick_is_not_included() {
        let period = Period::Daily;
        let tick = 50;
        let mut log = EventLog::new(EventLogConfig::default());
        let future = crafted_at(51);
        log.record(future);

        let era = Era::NoToolUse;
        let dyn_facts = dynamics(0.0, 0.0, 0.0);
        let label = PopulationLabel::Default(RegionId::new(0));

        let digest = generate_digest(period, tick, era, dyn_facts, label, &log);
        assert!(digest.highlighted_events.is_empty());
    }

    #[test]
    fn an_empty_event_log_produces_the_no_notable_events_sentence() {
        let log = EventLog::new(EventLogConfig::default());
        let era = Era::NoToolUse;
        let dyn_facts = dynamics(0.0, 0.0, 0.0);
        let label = PopulationLabel::Default(RegionId::new(0));

        let digest = generate_digest(Period::Daily, 1_000, era, dyn_facts, label, &log);
        assert!(digest.highlighted_events.is_empty());
        assert_eq!(
            digest.narration.events_sentence,
            narrator::NO_NOTABLE_EVENTS_SENTENCE
        );
    }

    #[test]
    fn generate_digest_is_a_pure_function_same_inputs_produce_the_same_output() {
        let mut log = EventLog::new(EventLogConfig::default());
        log.record(crafted_at(10));
        let era = Era::OpportunisticToolUse;
        let dyn_facts = dynamics(0.3, 0.3, 0.3);
        let label = PopulationLabel::Default(RegionId::new(1));

        let first = generate_digest(Period::Weekly, 20, era, dyn_facts, label.clone(), &log);
        let second = generate_digest(Period::Weekly, 20, era, dyn_facts, label, &log);
        assert_eq!(first, second);
    }
}
