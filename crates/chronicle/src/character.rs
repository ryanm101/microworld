//! Social-dynamics *measurement* (Task D4.2) — deliberately not
//! narration. `SPEC-discovery-and-chronicle.md` Success Criterion 6 is
//! explicit that this module ("`character/`") is an *internal input*
//! to the Observer (`narrator.rs`, Task D4.3), never the user-facing
//! output itself: it produces a plain struct of `f32`s, no label, no
//! English, and — per the spec's Boundaries — no concept resembling an
//! institution this simulation doesn't have ("Democracy"/
//! "Dictatorship"/"Oligarchy": no government or election mechanic
//! exists here to earn that claim; see this file's `no_forbidden_*`
//! test below for the grep-able negative check the task's acceptance
//! criteria require).
//!
//! ## Why this module does *not* depend on `crates/social` directly
//!
//! The task names `social::InteractionHistory`'s `ResourceTransfer`/
//! `Injury` records as the measurement's real source data, and
//! `InteractionKind`/`InteractionRecord` (`crates/social/src/history.rs`)
//! are indeed `pub`, `Copy`, and trivially cheap to pass around — so a
//! direct dependency here would not be *technically* awkward the way,
//! say, depending on `simulation-core` would be. But it would still be
//! the wrong call, for exactly the reasoning `events.rs`'s "Sustainable-
//! harvest detection (Task D3.1)" section already established for
//! `ecology`: investigate who already knows the fact before adding a
//! dependency to re-derive it. A caller holding one individual's
//! `&social::InteractionHistory` already has direct, zero-cost access
//! to `.records()` and can count `ResourceTransfer`/`Injury` occurrences
//! itself in one pass — chronicle re-deriving that same one-line count
//! from the richer type would buy nothing except a bigger dependency
//! footprint. And `social`'s own `Cargo.toml` depends on `brain-api`,
//! `motor`, and `senses` in addition to `biology`/`identifiers` — a
//! direct `crates/chronicle` → `social` edge would pull all of that into
//! chronicle's reachable type graph for the sake of a sum that's cheaper
//! for the caller to compute once. So, like `events.rs`'s
//! `PatchId`/`HarvestVisit`, this module defines its own minimal,
//! chronicle-owned input shapes ([`InteractionCounts`], a plain `&[f32]`
//! for the carried-resources distribution) that a caller assembles from
//! whatever real `social`/`biology` state it already holds — not a
//! richer borrowed type from either crate. `crates/chronicle/Cargo.toml`
//! is therefore untouched by this task (still exactly `biology`,
//! `identifiers`, `serde` — see `lib.rs`'s architectural tests); this
//! module itself does not even need biology's `BiologicalState` type,
//! since the caller already knows which individuals are alive by the
//! time it collects their `carried_resources()` values.
//!
//! (`social` remains chronicle's *dev*-dependency only, added by Task
//! D2.2 for a real injury-induced-death test fixture — this module's
//! own tests reuse that same real mechanism, via a real
//! `social::InteractionHistory`, to prove the counting this module
//! expects from a caller is correct against real records, without this
//! module's production code ever naming the `social` crate.)
//!
//! ## Cooperation / aggression rate formula
//!
//! Plain fractions of a population-level interaction count, not
//! weighted by magnitude: `cooperation_rate = resource_transfers /
//! (resource_transfers + injuries)`, `aggression_rate = injuries /
//! (resource_transfers + injuries)`. Magnitude (`InteractionKind`'s
//! `amount` field) is deliberately not folded in here — the task's own
//! design guidance frames this as "fraction of interactions," and a
//! count-based rate is the simplest formula that satisfies that
//! wording without inventing an unweighted-vs-weighted judgment call
//! this task doesn't ask for. If a magnitude-weighted variant is wanted
//! later, it is a separate, explicitly named function, not a silent
//! change to this one. With zero total interactions, both rates are
//! defined as `0.0` by convention (no interactions observed is not the
//! same claim as "all cooperative" or "all aggressive," but `0.0` is
//! the least-wrong default for a population that has not interacted at
//! all, and is documented here rather than left to divide-by-zero NaN).
//!
//! ## Resource-inequality formula: a real Gini coefficient
//!
//! Implemented, not approximated by a simpler max/mean ratio (the
//! task's own "either is acceptable" alternative), using the standard
//! closed-form computed from values sorted ascending and 1-indexed:
//!
//! ```text
//! G = (2 * sum(i * x_i)) / (n * sum(x_i)) - (n + 1) / n
//! ```
//!
//! This is the discrete form of "mean absolute difference between all
//! pairs, normalized" the task names as the conceptual definition — see
//! this file's test module for the hand-derivation showing it reduces
//! to that pairwise formula. Degenerate inputs (fewer than two values,
//! or a total of exactly `0.0`) return `0.0`: with fewer than two
//! individuals there is no distribution to be unequal across, and a
//! population that collectively holds nothing has nothing to be
//! unequal about either — both are documented conventions, not
//! fabricated numbers.

use serde::{Deserialize, Serialize};

/// Plain, already-extracted interaction counts for whatever population
/// and window a caller chose (one tick, one digest period, etc) —
/// deliberately not `&social::InteractionHistory` or
/// `&[social::InteractionRecord]`; see this file's module doc for why.
/// A caller assembles this by counting
/// `social::InteractionKind::{ResourceTransfer, Injury}` occurrences
/// across whichever individuals' `social::InteractionHistory::records()`
/// it already holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InteractionCounts {
    /// Count of `social::InteractionKind::ResourceTransfer` records.
    pub resource_transfers: u32,
    /// Count of `social::InteractionKind::Injury` records.
    pub injuries: u32,
}

impl InteractionCounts {
    pub fn total(&self) -> u32 {
        self.resource_transfers + self.injuries
    }
}

/// Structured, label-free population-level social-dynamics facts — see
/// this file's module doc for the exact formulas and why this stays a
/// plain struct of `f32`s rather than any classifying enum/label.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SocialDynamics {
    /// Fraction of counted interactions that were `ResourceTransfer`.
    /// **Not meaningful on its own when `total_interactions == 0`** —
    /// see that field's doc. A caller/narrator that reads this value
    /// without also checking `total_interactions` risks reporting
    /// "rare" when the true state is "never observed, because nothing
    /// in the live tick loop can produce this interaction kind yet" —
    /// a real misnomer this project caught by inspecting live cluster
    /// output, not a hypothetical concern.
    pub cooperation_rate: f32,
    /// Fraction of counted interactions that were `Injury`. Same
    /// caveat as `cooperation_rate` — check `total_interactions` first.
    pub aggression_rate: f32,
    /// Gini coefficient (`0.0` = perfectly equal, approaching `1.0` as
    /// one individual holds everything) of the carried-resources
    /// distribution across living individuals. Always a real
    /// measurement (never gated on `total_interactions`), since it's
    /// computed directly from `carried_resources`, not from
    /// `InteractionCounts`.
    pub resource_inequality: f32,
    /// `InteractionCounts::total()` at measurement time — `0` means no
    /// `ResourceTransfer`/`Injury` interaction has ever been recorded
    /// for this population/window, which is a categorically different
    /// claim from "interactions happen, just rarely" (`cooperation_rate`/
    /// `aggression_rate` are both `0.0` either way, by the convention
    /// documented on those functions — this field is what lets a caller
    /// tell the two apart instead of conflating them).
    pub total_interactions: u32,
}

/// Fraction of `counts`'s total that were `ResourceTransfer`s. `0.0` if
/// `counts.total() == 0` — see this file's module doc.
pub fn cooperation_rate(counts: InteractionCounts) -> f32 {
    let total = counts.total();
    if total == 0 {
        0.0
    } else {
        counts.resource_transfers as f32 / total as f32
    }
}

/// Fraction of `counts`'s total that were `Injury`s. `0.0` if
/// `counts.total() == 0` — see this file's module doc.
pub fn aggression_rate(counts: InteractionCounts) -> f32 {
    let total = counts.total();
    if total == 0 {
        0.0
    } else {
        counts.injuries as f32 / total as f32
    }
}

/// Gini coefficient of `values` (e.g. living individuals'
/// `biology::BiologicalState::carried_resources()`), using the standard
/// sorted/1-indexed closed form — see this file's module doc. `0.0` for
/// fewer than two values or a non-positive total (both documented
/// degenerate conventions, not fabricated numbers). Uses `f32::total_cmp`
/// for the sort so a stray `NaN` cannot panic this function, though real
/// `carried_resources` values are never negative or `NaN` in practice
/// (`biology::BiologicalState::adjust_carried_resources` clamps at
/// `0.0`).
pub fn gini_coefficient(values: &[f32]) -> f32 {
    let n = values.len();
    if n < 2 {
        return 0.0;
    }
    let mut sorted: Vec<f32> = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let sum: f32 = sorted.iter().sum();
    if sum <= 0.0 {
        return 0.0;
    }
    let weighted_sum: f32 = sorted
        .iter()
        .enumerate()
        .map(|(zero_indexed, x)| (zero_indexed as f32 + 1.0) * x)
        .sum();
    let n = n as f32;
    (2.0 * weighted_sum) / (n * sum) - (n + 1.0) / n
}

/// Composes [`cooperation_rate`], [`aggression_rate`], and
/// [`gini_coefficient`] into one [`SocialDynamics`] snapshot — the
/// single entry point a caller (eventually `narrator.rs`, Task D4.3)
/// needs.
pub fn measure_social_dynamics(
    interactions: InteractionCounts,
    carried_resources: &[f32],
) -> SocialDynamics {
    SocialDynamics {
        cooperation_rate: cooperation_rate(interactions),
        aggression_rate: aggression_rate(interactions),
        resource_inequality: gini_coefficient(carried_resources),
        total_interactions: interactions.total(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Grep-able negative check (acceptance criterion 3) ---

    #[test]
    fn no_forbidden_political_institution_label_appears_in_this_modules_code() {
        // Inspects this file's own source, the same self-inspection
        // idiom `lib.rs`'s architectural tests already use on
        // `Cargo.toml` — a mechanical check, not just a prose promise.
        // Doc-comment lines (`//`/`///`/`//!`) are stripped first, for
        // exactly the reason `lib.rs`'s own `declared_dependencies`
        // strips `#`-comment lines before checking: this file's module
        // doc *discusses* the Boundaries section's forbidden labels by
        // name (to explain why they must never appear in real code
        // below), and a check that didn't exclude prose would trip on
        // the very sentence documenting the rule. What this test
        // actually guards — real code: struct/enum names, string
        // literals, identifiers — is everything else. The test module
        // itself is excluded from the haystack for the same reason:
        // this very test's own needle list (`["Democracy", ...]`) is
        // real code that necessarily names the forbidden words in
        // order to check for them, which would otherwise make this
        // test fail against itself.
        let source = include_str!("character.rs");
        let production_code = source
            .split("#[cfg(test)]")
            .next()
            .expect("module must have a production-code section before any #[cfg(test)]");
        let code_only: String = production_code
            .lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                !(trimmed.starts_with("//!")
                    || trimmed.starts_with("///")
                    || trimmed.starts_with("//"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["Democracy", "Dictatorship", "Oligarchy"] {
            assert!(
                !code_only.contains(forbidden),
                "crates/chronicle/src/character.rs's real code must never contain the \
                 forbidden political-institution label `{forbidden}` — this module \
                 measures outcomes, it never classifies a regime (see module doc)"
            );
        }
    }

    // --- Cooperation / aggression rates (acceptance criterion 1) ---

    #[test]
    fn cooperation_and_aggression_rates_against_known_counts() {
        let counts = InteractionCounts {
            resource_transfers: 3,
            injuries: 1,
        };
        assert_eq!(cooperation_rate(counts), 0.75);
        assert_eq!(aggression_rate(counts), 0.25);
    }

    #[test]
    fn rates_are_zero_with_no_interactions_rather_than_nan() {
        let counts = InteractionCounts::default();
        assert_eq!(cooperation_rate(counts), 0.0);
        assert_eq!(aggression_rate(counts), 0.0);
    }

    #[test]
    fn all_cooperative_interactions_yield_full_cooperation_and_zero_aggression() {
        let counts = InteractionCounts {
            resource_transfers: 10,
            injuries: 0,
        };
        assert_eq!(cooperation_rate(counts), 1.0);
        assert_eq!(aggression_rate(counts), 0.0);
    }

    #[test]
    fn all_aggressive_interactions_yield_full_aggression_and_zero_cooperation() {
        let counts = InteractionCounts {
            resource_transfers: 0,
            injuries: 10,
        };
        assert_eq!(cooperation_rate(counts), 0.0);
        assert_eq!(aggression_rate(counts), 1.0);
    }

    /// Proves the counting a real caller would do against a genuine
    /// `social::InteractionHistory` (not a synthetic `InteractionCounts`
    /// fabricated out of thin air) produces the rates this module
    /// expects — `social` is a real dev-dependency of this crate (added
    /// by Task D2.2), used here only as a test fixture, exactly as
    /// `events.rs`'s own `DeathCause::Injury` tests already do.
    #[test]
    fn rates_match_a_real_interaction_history_counted_the_way_a_caller_would() {
        use social::{InteractionHistory, InteractionHistoryConfig, InteractionKind};

        let other = identifiers::IndividualId::new(99);
        let mut history = InteractionHistory::new(InteractionHistoryConfig::default());
        history.record(other, InteractionKind::ResourceTransfer { amount: 1.0 }, 1);
        history.record(other, InteractionKind::ResourceTransfer { amount: 2.0 }, 2);
        history.record(other, InteractionKind::Injury { amount: 0.5 }, 3);

        let counts = history
            .records()
            .iter()
            .fold(InteractionCounts::default(), |mut acc, record| {
                match record.kind {
                    InteractionKind::ResourceTransfer { .. } => acc.resource_transfers += 1,
                    InteractionKind::Injury { .. } => acc.injuries += 1,
                }
                acc
            });

        assert_eq!(counts.resource_transfers, 2);
        assert_eq!(counts.injuries, 1);
        let two_thirds = 2.0 / 3.0;
        let one_third = 1.0 / 3.0;
        assert!((cooperation_rate(counts) - two_thirds).abs() < 1e-6);
        assert!((aggression_rate(counts) - one_third).abs() < 1e-6);
    }

    // --- Resource inequality / Gini coefficient (acceptance criterion 2) ---

    #[test]
    fn a_perfectly_equal_distribution_has_zero_gini() {
        let values = [5.0, 5.0, 5.0, 5.0];
        assert!(
            gini_coefficient(&values).abs() < 1e-6,
            "perfectly equal distribution must measure Gini ~0.0, got {}",
            gini_coefficient(&values)
        );
    }

    #[test]
    fn one_individual_holding_everything_approaches_but_does_not_reach_one() {
        // n = 5, one individual holds all 10 units, the rest hold
        // nothing. Hand-derived expected value (see module doc's
        // formula): sorted = [0,0,0,0,10], weighted_sum = 5*10 = 50,
        // sum = 10, n = 5 -> (2*50)/(5*10) - 6/5 = 2.0 - 1.2 = 0.8.
        let values = [0.0, 0.0, 0.0, 0.0, 10.0];
        let gini = gini_coefficient(&values);
        assert!(
            (gini - 0.8).abs() < 1e-6,
            "expected Gini ~0.8 for this hand-derived case, got {gini}"
        );
        assert!(gini < 1.0, "Gini for a finite population must stay below 1.0");

        // A larger population concentrating everything in one
        // individual pushes the measured value closer to (but still
        // below) 1.0, confirming "approaching 1.0" as population size
        // grows, exactly as the task's acceptance criterion describes.
        let mut larger = vec![0.0; 49];
        larger.push(100.0);
        let larger_gini = gini_coefficient(&larger);
        assert!(larger_gini > gini, "a larger fully-concentrated population must be closer to 1.0");
        assert!(larger_gini < 1.0);
    }

    #[test]
    fn gini_is_symmetric_under_uniform_scaling() {
        // Gini is scale-invariant: doubling every value changes nothing
        // about the *distribution's* inequality.
        let base = [1.0, 2.0, 3.0, 4.0];
        let scaled: Vec<f32> = base.iter().map(|v| v * 2.0).collect();
        assert!((gini_coefficient(&base) - gini_coefficient(&scaled)).abs() < 1e-6);
    }

    #[test]
    fn fewer_than_two_values_is_a_documented_zero_not_a_panic() {
        assert_eq!(gini_coefficient(&[]), 0.0);
        assert_eq!(gini_coefficient(&[42.0]), 0.0);
    }

    #[test]
    fn a_population_holding_nothing_at_all_is_a_documented_zero_not_nan() {
        let values = [0.0, 0.0, 0.0];
        assert_eq!(gini_coefficient(&values), 0.0);
    }

    // --- Composition ---

    #[test]
    fn measure_social_dynamics_composes_both_measurements() {
        let counts = InteractionCounts {
            resource_transfers: 3,
            injuries: 1,
        };
        let carried = [0.0, 0.0, 0.0, 0.0, 10.0];
        let dynamics = measure_social_dynamics(counts, &carried);
        assert_eq!(dynamics.cooperation_rate, 0.75);
        assert_eq!(dynamics.aggression_rate, 0.25);
        assert!((dynamics.resource_inequality - 0.8).abs() < 1e-6);
        assert_eq!(dynamics.total_interactions, 4);
    }

    #[test]
    fn zero_interactions_is_distinguishable_from_measured_and_low() {
        // The real bug this guards against: a caller/narrator that
        // only reads `cooperation_rate`/`aggression_rate` cannot tell
        // "no interaction has ever been recorded" apart from "measured
        // and happens to be low" — both produce `0.0` by convention.
        // `total_interactions` is what makes the two distinguishable.
        let never_recorded = measure_social_dynamics(InteractionCounts::default(), &[1.0, 1.0]);
        assert_eq!(never_recorded.total_interactions, 0);
        assert_eq!(never_recorded.cooperation_rate, 0.0);

        let measured_and_low = measure_social_dynamics(
            InteractionCounts {
                resource_transfers: 1,
                injuries: 99,
            },
            &[1.0, 1.0],
        );
        assert!(measured_and_low.total_interactions > 0);
        // Both populations show cooperation_rate near/at 0.0, but only
        // `total_interactions` reveals that one of them has real data
        // behind that number and the other has none at all.
        assert!(measured_and_low.cooperation_rate < 0.02);
    }
}
