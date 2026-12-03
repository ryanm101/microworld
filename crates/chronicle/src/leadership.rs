//! Simulated informal leadership — `SPEC-discovery-and-chronicle.md`'s
//! Open Question: "tallying which individuals get imitated most, as an
//! honest, earned analogue of population influence." `social::imitate`
//! (SPEC-communication-social.md §27) was real and tested, and the
//! gap-closing task that landed alongside this file wires it into a
//! real, live tick-loop pass (`simulation_core::apply_tick_imitation`)
//! — this file is the chronicle-side measurement half: a bounded tally
//! of *who* gets imitated, never anything that feeds back into why.
//!
//! ## Rolling window design: same shape as `era.rs`/`naming.rs`
//!
//! [`LeadershipWindow`] deliberately reuses the exact *shape* of
//! `era.rs`'s [`crate::era::ResourceUsageWindow`] and `naming.rs`'s
//! [`crate::naming::SelfNamingWindow`] — a fixed-capacity ring buffer
//! (`VecDeque`) over the last N real imitation-observation facts,
//! oldest evicted first, with no tick parameter anywhere in this file.
//! "Who gets imitated most" is, like era classification and self-naming,
//! a property of a population's *recent* behavior, not a lifetime
//! cumulative counter that can never reflect a change in who is
//! currently influential — the window itself is what provides that
//! recency, exactly as `era.rs`'s own module doc argues for tool-use
//! composition.
//!
//! [`LEADERSHIP_WINDOW_CAPACITY`] is a **placeholder, not calibrated**
//! against any real measured distribution — same status as every other
//! rolling-window capacity this crate defines
//! (`ERA_WINDOW_CAPACITY`, `SELF_NAMING_WINDOW_CAPACITY`), and the same
//! status `SPEC-discovery-and-chronicle.md`'s Open Questions section
//! already flags for this exact family of constant ("placeholders
//! pending a calibration pass").
//!
//! ## Why this takes a plain `IndividualId`, not an `ActionIntent`/reward pair
//!
//! The task this file answers is narrowly "who gets imitated most," not
//! "what gets imitated, or how well it paid off" — `events.rs`'s own
//! module doc and `era.rs`'s/`naming.rs`'s both already establish the
//! precedent of carrying only the minimal fact a tally actually needs
//! (see `era.rs`'s "Why `(energy_amount, used_tool)` facts" and
//! `naming.rs`'s "Why this takes plain `u8` signal indices" sections).
//! A caller that already resolved a real `social::imitate` call this
//! tick (`simulation_core::apply_tick_imitation`) already knows exactly
//! which demonstrator was observed; this file needs nothing more than
//! that one `IndividualId` to build the tally. This also means
//! **crates/chronicle gains zero new dependency for this task** —
//! `identifiers::IndividualId` was already a real, deliberate dependency
//! (Task D2.1) — `Cargo.toml` and `lib.rs`'s architectural tests are
//! unchanged, the same mechanical evidence `era.rs`/`naming.rs` already
//! use to back their own equivalent claims.
//!
//! ## Read-only, measurement-only — the same boundary every other module here keeps
//!
//! [`LeadershipWindow`] only ever counts; [`most_imitated`] only ever
//! ranks what's already been counted. Neither this file nor its caller
//! contract feeds anything back into `biology::calculate_reward`,
//! action legality, or any other simulation mechanic —
//! `SPEC-discovery-and-chronicle.md`'s Boundaries ("Never: let chronicle
//! output affect...") and this crate's own D7.1-reviewed "chronicle can
//! read simulation state; it can never write it" invariant (see
//! `lib.rs`'s module doc) apply here exactly as they do to `Era`/
//! `PopulationLabel`/every detected `Event`. Simulated "informal
//! leadership" is observed, narrated material, never a mechanical
//! advantage.

use std::collections::VecDeque;

use identifiers::IndividualId;

/// Number of most-recent [`ImitationFact`]s [`LeadershipWindow`]
/// remembers at once. **Placeholder, not calibrated** — see this file's
/// module doc. Same shape-only justification as `era.rs`'s
/// `ERA_WINDOW_CAPACITY`/`naming.rs`'s `SELF_NAMING_WINDOW_CAPACITY`:
/// large enough that a single new observation can't instantly swing who
/// currently ranks first, small enough to still reflect a population's
/// genuinely recent imitation activity rather than its entire lifetime
/// history.
pub const LEADERSHIP_WINDOW_CAPACITY: usize = 50;

/// One real, already-observed fact: `demonstrator` was the individual
/// whose action an observer actually imitated this tick (a real
/// `social::imitate` call landed, via
/// `simulation_core::apply_tick_imitation`) — see this file's module
/// doc ("Why this takes a plain `IndividualId`") for why this is the
/// whole fact, not a richer payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImitationFact {
    pub demonstrator: IndividualId,
}

/// Configuration for one [`LeadershipWindow`] — mirrors `era.rs`'s
/// `EraWindowConfig`/`naming.rs`'s `SelfNamingWindowConfig` pairing for
/// the identical reason: a bounded accumulator's capacity is a real,
/// documented choice, not a magic number buried in a constructor call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeadershipWindowConfig {
    pub capacity: usize,
}

impl Default for LeadershipWindowConfig {
    fn default() -> Self {
        Self {
            capacity: LEADERSHIP_WINDOW_CAPACITY,
        }
    }
}

/// Rolling window of a population's real, recent imitation-observation
/// facts — see this file's module doc ("Rolling window design") for why
/// this is a fixed-capacity ring buffer with no tick parameter, the same
/// shape as `era.rs`'s `ResourceUsageWindow`/`naming.rs`'s
/// `SelfNamingWindow`. Chronicle-owned bookkeeping only, exactly like
/// every other rolling window in this crate — never holds, nor mutates,
/// any simulation-state type, and never influences one either (see this
/// file's module doc, "Read-only, measurement-only").
#[derive(Debug, Clone)]
pub struct LeadershipWindow {
    config: LeadershipWindowConfig,
    facts: VecDeque<ImitationFact>,
}

impl LeadershipWindow {
    pub fn new(config: LeadershipWindowConfig) -> Self {
        assert!(
            config.capacity > 0,
            "leadership window capacity must be positive"
        );
        Self {
            config,
            facts: VecDeque::with_capacity(config.capacity),
        }
    }

    /// Convenience constructor using [`LEADERSHIP_WINDOW_CAPACITY`] —
    /// the common case, matching `ResourceUsageWindow::with_default_
    /// capacity`/`SelfNamingWindow::with_default_capacity`'s equivalent
    /// idiom elsewhere in this crate.
    pub fn with_default_capacity() -> Self {
        Self::new(LeadershipWindowConfig::default())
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

    /// Record one real imitation-observation fact. If already at
    /// capacity, the oldest (first-recorded) fact is evicted first,
    /// deterministically — the same FIFO discipline
    /// `ResourceUsageWindow::record`/`SelfNamingWindow::record` already
    /// use elsewhere in this crate.
    pub fn record(&mut self, fact: ImitationFact) {
        if self.facts.len() >= self.config.capacity {
            self.facts.pop_front();
        }
        self.facts.push_back(fact);
    }

    /// Ranks every demonstrator currently in the window by how often
    /// they were the observed source, most-imitated first. Ties are
    /// broken by ascending `IndividualId` — deterministic, the same
    /// discipline `naming.rs`'s `signal_frequencies` already uses for
    /// its own frequency-tie-break (there, ascending signal index;
    /// here, ascending individual id), so two windows with the same
    /// multiset of facts always rank identically regardless of
    /// `HashMap` iteration order. An empty window ranks nobody (an
    /// empty `Vec`, not a panic or a fabricated entry).
    pub fn most_imitated(&self) -> Vec<(IndividualId, usize)> {
        let mut counts: std::collections::HashMap<IndividualId, usize> =
            std::collections::HashMap::new();
        for fact in &self.facts {
            *counts.entry(fact.demonstrator).or_insert(0) += 1;
        }
        let mut ranked: Vec<(IndividualId, usize)> = counts.into_iter().collect();
        ranked.sort_by(|(id_a, count_a), (id_b, count_b)| count_b.cmp(count_a).then(id_a.cmp(id_b)));
        ranked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn individual(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    fn fact(demonstrator: IndividualId) -> ImitationFact {
        ImitationFact { demonstrator }
    }

    // --- Rolling window mechanics (same discipline as era.rs/naming.rs) ---

    #[test]
    fn a_fresh_window_is_empty_and_ranks_nobody() {
        let window = LeadershipWindow::with_default_capacity();
        assert!(window.is_empty());
        assert_eq!(window.len(), 0);
        assert_eq!(window.most_imitated(), Vec::new());
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_recording() {
        let config = LeadershipWindowConfig { capacity: 5 };
        let mut window = LeadershipWindow::new(config);
        for n in 0..200u64 {
            window.record(fact(individual(n)));
            assert!(
                window.len() <= config.capacity,
                "leadership window exceeded its configured capacity at fact {n}"
            );
        }
        assert_eq!(window.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_fifo_oldest_fact_goes_first() {
        let mut window = LeadershipWindow::new(LeadershipWindowConfig { capacity: 2 });
        window.record(fact(individual(1))); // will be evicted
        window.record(fact(individual(2)));
        window.record(fact(individual(2)));
        // The evicted fact's demonstrator must not count anymore.
        assert_eq!(window.most_imitated(), vec![(individual(2), 2)]);
    }

    // --- Acceptance criterion: a more-often-observed demonstrator ranks above a less-often-observed one ---

    #[test]
    fn a_demonstrator_observed_more_often_ranks_above_one_observed_less_over_several_ticks() {
        let mut window = LeadershipWindow::with_default_capacity();
        // Simulates real facts accumulated over several real ticks: the
        // same sustained-demonstrator case
        // `simulation_core::apply_tick_imitation`'s own doc comment
        // names as "how a sustained demonstrator naturally accumulates
        // stronger influence."
        for _ in 0..7 {
            window.record(fact(individual(1)));
        }
        for _ in 0..3 {
            window.record(fact(individual(2)));
        }
        window.record(fact(individual(3)));

        let ranked = window.most_imitated();
        assert_eq!(
            ranked,
            vec![(individual(1), 7), (individual(2), 3), (individual(3), 1)],
            "ranking must be strictly most-imitated-first"
        );
    }

    #[test]
    fn most_imitated_breaks_ties_by_ascending_individual_id() {
        let mut window = LeadershipWindow::with_default_capacity();
        window.record(fact(individual(9)));
        window.record(fact(individual(2)));
        assert_eq!(
            window.most_imitated(),
            vec![(individual(2), 1), (individual(9), 1)],
            "a tied count must break deterministically by ascending IndividualId"
        );
    }

    #[test]
    fn a_single_blip_does_not_flip_who_currently_ranks_first() {
        let mut window = LeadershipWindow::new(LeadershipWindowConfig { capacity: 10 });
        for _ in 0..10 {
            window.record(fact(individual(1)));
        }
        assert_eq!(window.most_imitated()[0], (individual(1), 10));

        // One new fact about a different demonstrator evicts exactly
        // one old fact about the leader (capacity already full) — the
        // leader's count drops by one, not to zero, same bounded-
        // smoothing property `era.rs`'s own
        // `a_single_blip_does_not_flip_a_population_sitting_well_within_regular_tool_use`
        // test proves for its own window.
        window.record(fact(individual(2)));
        let ranked = window.most_imitated();
        assert_eq!(
            ranked[0],
            (individual(1), 9),
            "one blip must not flip who currently ranks first"
        );
    }

    #[test]
    fn window_capacity_must_be_positive() {
        let result = std::panic::catch_unwind(|| {
            LeadershipWindow::new(LeadershipWindowConfig { capacity: 0 });
        });
        assert!(result.is_err(), "a zero-capacity window must panic, not silently exist");
    }
}
