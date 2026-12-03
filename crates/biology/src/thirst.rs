//! Translates sustained extreme thirst into health damage.
//!
//! Mirrors [`crate::metabolism::apply_metabolic_consequences`]'s/
//! [`crate::thermal::apply_thermal_consequences`]'s exact shape: same
//! [`DeficitCurve`] type and `coefficient * depth^exponent` formula,
//! same zero-below-onset / continuous-acceleration-above-onset damage
//! model, same dead-individual no-op guard. The one deliberate
//! *difference* from `metabolism`'s hunger/starvation model: thirst
//! drains `health` directly, the old, simpler, single-vital pattern
//! hunger itself used *before* `energy_capacity` existed.
//! SPEC-energy-and-nutrition.md's two-tier capacity model exists
//! specifically to resolve "two independent deficits, both capable of
//! zeroing `health`, with no way to tell which one actually did it"
//! (see `metabolism`'s own doc comment) — but that ambiguity was
//! between *hunger and energy*, both food-governed. Thirst is a
//! structurally separate vital with its own dedicated, unambiguous
//! `DeathCause::Dehydration` (tagged directly from this module's own
//! return value — see [`apply_thirst_consequences`]'s doc comment, and
//! `chronicle::infer_death_cause`'s), so it doesn't need, and
//! deliberately doesn't get, a second capacity-style ceiling just to
//! stay distinguishable from starvation.
//!
//! This module reuses [`crate::metabolism::DeficitCurve`] rather than
//! defining an equivalent type, for the same reason `thermal` already
//! does: it's already `pub(crate)` and its formula is exactly what this
//! module needs too.
//!
//! **Placeholder, uncalibrated defaults** — see [`ThirstConfig::default`]'s
//! own doc comment for why the onset/curve constants are deliberately
//! conservative relative to `metabolism`'s hunger curve: unlike food,
//! drinkable water is sparse and brains have no directed sense toward
//! it (see `simulation_core::sense`'s doc comment), so an aggressive
//! curve here would make dehydration a near-certain killer regardless
//! of behavior — the same "unconditional health drain" failure mode
//! `metabolism`'s own doc comment warns a starvation mechanism must
//! avoid.

use crate::metabolism::DeficitCurve;
use crate::BiologicalState;

/// Onset point and curve shape for thirst-driven health damage.
#[derive(Debug, Clone, Copy)]
pub struct ThirstConfig {
    /// Thirst level at which dehydration damage begins to apply at
    /// all. Below this, damage is exactly zero.
    pub onset_thirst: f32,
    /// Shape of the curve draining `health` once thirst crosses
    /// [`onset_thirst`](Self::onset_thirst).
    pub curve: DeficitCurve,
}

impl Default for ThirstConfig {
    /// UNCALIBRATED placeholder (see module doc comment). `onset_thirst`
    /// is set higher than `MetabolicConfig::default`'s
    /// `starvation_onset_hunger` (`0.6` vs. `0.5`), and `curve`'s
    /// coefficient is set lower than `starvation_curve`'s (`0.0004` vs.
    /// `0.0006`) — both deliberately gentler than hunger's own curve,
    /// not an oversight: see `simulation_core::THIRST_PER_TICK`'s own
    /// doc comment (the real per-tick rise rate this onset/curve pairs
    /// with) for why. Re-measured against
    /// the real `region-node` survival canary, not just assumed safe —
    /// see that constant's own doc comment for the exact reasoning and
    /// `thirst`'s own
    /// `sustained_max_thirst_eventually_kills_within_a_wide_placeholder_window`
    /// test below for the real numbers this produces.
    fn default() -> Self {
        Self {
            onset_thirst: 0.6,
            curve: DeficitCurve {
                damage_coefficient: 0.0004,
                damage_exponent: 4.0,
            },
        }
    }
}

/// Apply one tick of dehydration consequence: sustained thirst past
/// [`ThirstConfig::onset_thirst`] drains `health` directly. A no-op
/// (returns `false`, no mutation) on an already-dead individual.
///
/// Returns whether *this exact call* was the one that drove `health`
/// to `0.0` and killed the individual — a direct, non-inferred fact
/// (checked by comparing `is_alive()` immediately before and after this
/// call's own `adjust_health`), not something derived after the fact
/// from final state the way `Starvation`/`OldAge` are in
/// `chronicle::infer_death_cause`. This is what lets a caller tag
/// `DeathCause::Dehydration` with the same "direct signal" confidence
/// `recently_attacked_by_predator` already gives `DeathCause::Predation`
/// — see that function's doc comment for the exact priority-ordering
/// discipline this new signal follows.
pub fn apply_thirst_consequences(biology: &mut BiologicalState, config: &ThirstConfig) -> bool {
    if !biology.is_alive() {
        return false;
    }
    let thirst = biology.thirst();
    if thirst <= config.onset_thirst {
        return false;
    }
    let span = (1.0 - config.onset_thirst).max(f32::EPSILON);
    let depth = (thirst - config.onset_thirst) / span;
    let _ = biology.adjust_health(-config.curve.damage_for(depth));
    !biology.is_alive()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn thirst_at_or_below_onset_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThirstConfig::default();
        state.adjust_thirst(config.onset_thirst).unwrap();
        for _ in 0..1000 {
            apply_thirst_consequences(&mut state, &config);
        }
        assert_eq!(
            state.health(),
            1.0,
            "health must be untouched at or below onset"
        );
        assert!(state.is_alive());
    }

    #[test]
    fn mild_thirst_just_past_onset_produces_near_zero_damage() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThirstConfig::default();
        let span = 1.0 - config.onset_thirst;
        state
            .adjust_thirst(config.onset_thirst + 0.05 * span)
            .unwrap();
        apply_thirst_consequences(&mut state, &config);
        let damage = 1.0 - state.health();
        assert!(
            damage < 0.0001,
            "mild deficit should barely register, got damage {damage}"
        );
    }

    #[test]
    fn damage_accelerates_nonlinearly_with_deficit_depth() {
        let config = ThirstConfig::default();
        let low = config.curve.damage_for(0.1);
        let high = config.curve.damage_for(0.9);
        assert!(low > 0.0, "a nonzero depth must produce nonzero damage");
        assert!(
            high > low * 9.0 * 2.0,
            "expected super-linear acceleration: depth 0.9 damage ({high}) should be \
             far more than 9x depth 0.1 damage ({low}), was only {}x",
            high / low
        );
    }

    #[test]
    fn sustained_max_thirst_eventually_kills_within_a_wide_placeholder_window() {
        // Unlike metabolism.rs's starvation test, this is NOT a claim
        // about a calibrated realistic dehydration timeline — just
        // proof the mechanism is genuinely load-bearing (eventually
        // fatal under sustained maximum thirst), with a deliberately
        // wide bound reflecting the placeholder status documented on
        // `ThirstConfig::default`.
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThirstConfig::default();
        state.adjust_thirst(1.0).unwrap();
        let mut ticks = 0;
        while state.is_alive() && ticks < 20_000 {
            apply_thirst_consequences(&mut state, &config);
            ticks += 1;
        }
        assert!(
            !state.is_alive(),
            "sustained maximum thirst must eventually be fatal"
        );
        assert_eq!(
            state.energy_capacity(),
            1.0,
            "dehydration must never touch energy_capacity — only health"
        );
    }

    #[test]
    fn regularly_hydrated_individuals_do_not_dehydrate_over_a_long_run() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThirstConfig::default();
        for _ in 0..5_000 {
            state.adjust_thirst(0.0005).unwrap();
            state.adjust_thirst(-0.3).unwrap(); // simulates a successful drink every tick
            apply_thirst_consequences(&mut state, &config);
        }
        assert!(
            state.is_alive(),
            "an individual that reliably drinks should not dehydrate"
        );
        assert_eq!(state.health(), 1.0);
    }

    #[test]
    fn a_dead_individual_is_left_unchanged_and_the_call_reports_not_fatal() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        let config = ThirstConfig::default();
        let fatal = apply_thirst_consequences(&mut state, &config);
        assert!(!fatal);
        assert_eq!(state.health(), 0.0);
    }

    #[test]
    fn the_call_that_actually_drives_health_to_zero_reports_fatal_true() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThirstConfig::default();
        state.adjust_thirst(1.0).unwrap();
        let mut fatal = false;
        for _ in 0..20_000 {
            fatal = apply_thirst_consequences(&mut state, &config);
            if fatal {
                break;
            }
        }
        assert!(fatal, "expected some call to report the fatal transition");
        assert!(!state.is_alive());
        // Confirm it really was *this* call, not a stale state check:
        // calling again on the now-dead individual must report `false`.
        assert!(!apply_thirst_consequences(&mut state, &config));
    }
}
