//! Leader-mediated contact resolution (`SPEC-migration-trade-and-
//! contact.md`). A real migration attempt is the one concrete,
//! already-specced moment two populations actually make contact; this
//! module decides whether that contact resolves friendly (trade) or
//! adversarial (a border skirmish), driven by the destination's own
//! sitting elected leader's real `biology::Traits` — never a new,
//! unearned "diplomacy" stat, and never a coin flip.
//!
//! ## Why a second, independent population-mood tally (not
//! chronicle's own `character::SocialDynamics::aggression_rate`)
//!
//! `chronicle`'s own `aggression_rate` is the obvious-looking source
//! for "how hostile has this population been lately" — but reading it
//! here would feed a real chronicle output back into a real gameplay
//! decision, violating the exact invariant `chronicle/src/lib.rs`'s
//! own "Architectural invariant" section documents, and the exact
//! reasoning `social::election`'s own module doc already gives for why
//! its formal-leadership tally must never share storage with
//! chronicle's own `LeadershipWindow`. [`PopulationMoodTally`] is this
//! module's own, wholly separate instance of that same "two
//! independent tallies, same real event stream" shape: it is fed the
//! identical real `social::InteractionKind::Injury`/`ResourceTransfer`
//! facts chronicle's own `InteractionCounts` is assembled from (both
//! ultimately sourced from each individual's own real
//! `social::InteractionHistory`, itself produced by real
//! `inflict_injury`/`transfer_resources` calls), but this module never
//! names `chronicle` at all — see this crate's `Cargo.toml` and the
//! `architectural_tests` module below for the mechanical proof.
//!
//! ## Decision function shape
//!
//! A deterministic weighted sum of the leader's own `aggression`
//! (higher → more likely adversarial) and `risk_tolerance` (higher →
//! more likely to risk a friendly opening even under some aggression),
//! plus the population-mood tally's current hostility level, compared
//! against a fixed threshold. Every weight/threshold below is a
//! placeholder, not yet calibrated against any real measurement — the
//! same "implementer judgment call, documented, not hidden" discipline
//! this project applies to every other uncalibrated constant (compare
//! `social::election::LEADER_IMITATION_BONUS`).
//!
//! ## No-leader fallback (Success Criterion 5)
//!
//! A region with no sitting elected leader yet — a real, reachable
//! state `social::election::ElectionState` already allows before any
//! real election has occurred, or if the sitting leader's own record
//! has somehow dropped out of the destination's live population —
//! cannot have its stance decided by an absent individual's traits.
//! [`resolve_contact_for_destination`] documents the fallback actually
//! chosen: an optimistic default (friendly). This keeps the migration
//! pipeline itself from being systematically punishing before a
//! population has even held its first election, at the acknowledged
//! cost of a pre-election destination never resolving adversarially.
//! This is a deliberate, documented choice among the open candidates
//! `SPEC-migration-trade-and-contact.md`'s own Open Questions section
//! named — not a silent default and not a panic.

use std::collections::VecDeque;

/// Capacity of [`PopulationMoodTally`]'s rolling window — mirrors
/// `social::election::ELECTION_TALLY_CAPACITY`'s own placeholder
/// shape/magnitude for the identical "how much recent history counts"
/// judgment call. Placeholder, not yet calibrated.
pub const MOOD_TALLY_CAPACITY: usize = 50;

/// How much the leader's own `aggression` trait contributes to the
/// adversarial score. Placeholder, not yet calibrated.
pub const AGGRESSION_WEIGHT: f32 = 1.0;

/// How much the leader's own `risk_tolerance` trait *reduces* the
/// adversarial score (Decision 1: "risk_tolerance — high -> more
/// likely to risk a friendly opening even under some aggression").
/// Placeholder, not yet calibrated.
pub const RISK_TOLERANCE_WEIGHT: f32 = 0.5;

/// How much the real population-mood tally's current hostility level
/// contributes to the adversarial score. Placeholder, not yet
/// calibrated.
pub const MOOD_WEIGHT: f32 = 0.6;

/// The adversarial-score threshold above which contact resolves
/// [`ContactDecision::Adversarial`] rather than
/// [`ContactDecision::Friendly`]. Placeholder, not yet calibrated.
pub const ADVERSARIAL_THRESHOLD: f32 = 0.5;

/// What a destination region's sitting leader decided about an
/// arriving migrant — see this module's doc comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactDecision {
    /// Admit, and exchange real surplus resources (Decision 3).
    Friendly,
    /// The migrant takes a real injury (Decision 4).
    Adversarial,
}

/// A rolling, gameplay-owned tally of real `social::inflict_injury`/
/// `social::transfer_resources` consequences — see this module's doc
/// comment ("Why a second, independent population-mood tally") for why
/// this exists at all, and why it must never read `chronicle`.
///
/// Deliberately stores only a bounded FIFO of booleans (`true` =
/// hostile/`Injury`, `false` = friendly/`ResourceTransfer`), the same
/// "oldest evicted first, no refresh concept" discipline
/// `social::InteractionHistory`/`social::election::ElectionState`'s own
/// tally already use — a past real interaction doesn't get "more
/// recent" by happening again.
#[derive(Debug, Clone)]
pub struct PopulationMoodTally {
    recent: VecDeque<bool>,
}

impl Default for PopulationMoodTally {
    fn default() -> Self {
        Self::new()
    }
}

impl PopulationMoodTally {
    pub fn new() -> Self {
        Self {
            recent: VecDeque::with_capacity(MOOD_TALLY_CAPACITY),
        }
    }

    fn push(&mut self, hostile: bool) {
        if self.recent.len() >= MOOD_TALLY_CAPACITY {
            self.recent.pop_front();
        }
        self.recent.push_back(hostile);
    }

    /// Record one real `social::inflict_injury` consequence a caller
    /// actually observed this tick.
    pub fn record_hostile_event(&mut self) {
        self.push(true);
    }

    /// Record one real `social::transfer_resources` consequence a
    /// caller actually observed this tick.
    pub fn record_friendly_event(&mut self) {
        self.push(false);
    }

    /// Fraction of the tally's current window that was hostile — `0.0`
    /// (empty tally, or every recent event friendly) to `1.0` (every
    /// recent event hostile). `0.0` for an empty tally is the same
    /// "no interactions observed is not the same claim as 'all
    /// cooperative'" convention chronicle's own `character` module
    /// `aggression_rate` documents for the identical zero-total case —
    /// this module doesn't share that code, but the honest default is
    /// the same.
    pub fn hostility_level(&self) -> f32 {
        if self.recent.is_empty() {
            return 0.0;
        }
        let hostile_count = self.recent.iter().filter(|&&hostile| hostile).count();
        hostile_count as f32 / self.recent.len() as f32
    }
}

/// The pure decision function (Task C2.1): weighs a real sitting
/// leader's own `aggression`/`risk_tolerance` against the real
/// population-mood tally — see this module's doc comment for the
/// formula's placeholder weights. Does not handle the no-leader case;
/// see [`resolve_contact_for_destination`] for that (Task C2.2).
pub fn resolve_contact(leader_traits: &biology::Traits, mood: &PopulationMoodTally) -> ContactDecision {
    let adversarial_score = leader_traits.aggression * AGGRESSION_WEIGHT
        + mood.hostility_level() * MOOD_WEIGHT
        - leader_traits.risk_tolerance * RISK_TOLERANCE_WEIGHT;
    if adversarial_score > ADVERSARIAL_THRESHOLD {
        ContactDecision::Adversarial
    } else {
        ContactDecision::Friendly
    }
}

/// The real call-site entry point (Task C3.1 wires this in): resolves
/// contact for a destination that may or may not have a sitting leader
/// yet — see this module's doc comment ("No-leader fallback") for the
/// documented, deliberate choice this makes when `leader_traits` is
/// `None`.
pub fn resolve_contact_for_destination(
    leader_traits: Option<&biology::Traits>,
    mood: &PopulationMoodTally,
) -> ContactDecision {
    match leader_traits {
        Some(traits) => resolve_contact(traits, mood),
        None => ContactDecision::Friendly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traits_with(aggression: f32, risk_tolerance: f32) -> biology::Traits {
        biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, aggression, 0.5, risk_tolerance, 0.5, 50_000.0, 0.5)
    }

    #[test]
    fn a_fresh_tally_has_zero_hostility() {
        let tally = PopulationMoodTally::new();
        assert_eq!(tally.hostility_level(), 0.0);
    }

    #[test]
    fn a_real_hostile_event_raises_hostility_and_a_real_friendly_event_lowers_it() {
        let mut tally = PopulationMoodTally::new();
        tally.record_hostile_event();
        assert_eq!(tally.hostility_level(), 1.0);
        tally.record_friendly_event();
        assert_eq!(tally.hostility_level(), 0.5);
    }

    #[test]
    fn the_tally_evicts_the_oldest_entry_once_at_capacity() {
        let mut tally = PopulationMoodTally::new();
        for _ in 0..MOOD_TALLY_CAPACITY {
            tally.record_hostile_event();
        }
        assert_eq!(tally.hostility_level(), 1.0);
        tally.record_friendly_event();
        assert_eq!(
            tally.recent.len(),
            MOOD_TALLY_CAPACITY,
            "pushing past capacity must evict, not grow unboundedly"
        );
        assert!(
            tally.hostility_level() < 1.0,
            "the newly-pushed friendly event must actually be visible in the window"
        );
    }

    #[test]
    fn a_low_aggression_high_risk_tolerance_leader_resolves_friendly_with_no_population_mood_input() {
        let leader = traits_with(0.1, 0.9);
        let mood = PopulationMoodTally::new();
        assert_eq!(resolve_contact(&leader, &mood), ContactDecision::Friendly);
    }

    #[test]
    fn a_high_aggression_low_risk_tolerance_leader_resolves_adversarial_with_no_population_mood_input() {
        let leader = traits_with(0.9, 0.1);
        let mood = PopulationMoodTally::new();
        assert_eq!(resolve_contact(&leader, &mood), ContactDecision::Adversarial);
    }

    #[test]
    fn population_mood_is_a_real_input_that_can_tip_a_borderline_leader() {
        // Chosen so the leader alone sits just under the threshold
        // (friendly), but a saturated-hostile tally pushes it over —
        // proving Decision 2's "population mood is a second, real
        // input," not an inert parameter nobody's formula actually
        // reads.
        let leader = traits_with(0.45, 0.5);
        let calm = PopulationMoodTally::new();
        assert_eq!(resolve_contact(&leader, &calm), ContactDecision::Friendly);

        let mut hostile = PopulationMoodTally::new();
        for _ in 0..MOOD_TALLY_CAPACITY {
            hostile.record_hostile_event();
        }
        assert_eq!(resolve_contact(&leader, &hostile), ContactDecision::Adversarial);
    }

    #[test]
    fn no_leader_falls_back_to_the_documented_friendly_default() {
        let mut hostile = PopulationMoodTally::new();
        for _ in 0..MOOD_TALLY_CAPACITY {
            hostile.record_hostile_event();
        }
        assert_eq!(
            resolve_contact_for_destination(None, &hostile),
            ContactDecision::Friendly,
            "Success Criterion 5's documented fallback must hold even under a hostile tally"
        );
    }

    /// Success Criterion 1 / Task C2.1's own acceptance criterion: a
    /// real statistical sweep, not an assertion from the formula alone.
    /// Many random population-mood tallies are generated (a
    /// deterministic, seeded splitmix64-style generator — the same
    /// hand-rolled-PRNG convention `biology::founders`/`ecology`/
    /// `experiment-runner` already use in this project rather than
    /// pulling in an external `rand` dependency) and fed through both a
    /// low-aggression/high-risk-tolerance leader and a high-aggression/
    /// low-risk-tolerance leader; the low-aggression leader must
    /// resolve friendly measurably more often.
    fn next_u64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn random_mood_tally(state: &mut u64) -> PopulationMoodTally {
        let mut tally = PopulationMoodTally::new();
        let event_count = (next_u64(state) % MOOD_TALLY_CAPACITY as u64) as usize;
        for _ in 0..event_count {
            if next_u64(state).is_multiple_of(2) {
                tally.record_hostile_event();
            } else {
                tally.record_friendly_event();
            }
        }
        tally
    }

    #[test]
    fn a_statistical_sweep_shows_the_low_aggression_leader_resolves_friendly_measurably_more_often() {
        let low_aggression_leader = traits_with(0.2, 0.8);
        let high_aggression_leader = traits_with(0.8, 0.2);

        let mut state: u64 = 0xC0FF_EE11_2233_4455;
        const TRIALS: usize = 500;
        let mut low_friendly = 0;
        let mut high_friendly = 0;
        for _ in 0..TRIALS {
            let mood = random_mood_tally(&mut state);
            if resolve_contact(&low_aggression_leader, &mood) == ContactDecision::Friendly {
                low_friendly += 1;
            }
            if resolve_contact(&high_aggression_leader, &mood) == ContactDecision::Friendly {
                high_friendly += 1;
            }
        }

        assert!(
            low_friendly > high_friendly,
            "a real sweep over {TRIALS} randomized population-mood tallies must show the \
             low-aggression/high-risk-tolerance leader resolving friendly more often than the \
             high-aggression leader (low={low_friendly}, high={high_friendly})"
        );
    }
}

#[cfg(test)]
mod architectural_tests {
    //! Task C1.1's required mechanical proof (Success Criterion 4):
    //! `social::contact` must have zero dependency on `chronicle`, the
    //! same "declared dependencies" discipline `crates/chronicle`'s own
    //! `architectural_tests` module uses, applied in reverse.

    #[test]
    fn social_cargo_toml_does_not_depend_on_chronicle() {
        let manifest = include_str!("../Cargo.toml");
        let dependencies_section = manifest
            .split("[dependencies]")
            .nth(1)
            .expect("Cargo.toml must have a [dependencies] section");
        let declared: Vec<&str> = dependencies_section
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once(['=', ' ']).map(|(name, _)| name.trim()))
            .collect();
        assert!(
            !declared.contains(&"chronicle"),
            "crates/social/Cargo.toml must not depend on `chronicle` — social::contact's \
             population-mood tally must stay independent of chronicle's own tally (see this \
             module's doc comment)"
        );
    }

    #[test]
    fn contact_source_never_names_the_chronicle_path() {
        let source = include_str!("contact.rs");
        // Built from two literal pieces rather than written verbatim —
        // this test's own source text must not itself contain a copy
        // of the exact pattern it's scanning for, or it would always
        // trivially "find" its own assertion and the check would prove
        // nothing.
        let forbidden = format!("{}{}", "chronicle", "::");
        let occurrences = source.matches(forbidden.as_str()).count();
        assert_eq!(
            occurrences, 0,
            "social::contact's own source must never reference a chronicle path — the \
             population-mood tally here must be fed only real social/biology facts, never read \
             chronicle's own aggregate back (see this module's doc comment)"
        );
    }
}
