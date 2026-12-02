//! Translates sustained extreme body temperature (too cold or too hot)
//! into health damage.
//!
//! Mirrors [`crate::metabolism::apply_metabolic_consequences`] exactly:
//! same `DeficitCurve` shape (reused directly, not duplicated — see
//! below), same zero-below-onset / continuous-acceleration-above-onset
//! damage model, same dead-individual no-op guard. The one structural
//! difference is that `BiologicalState.temperature` has *two*
//! independent danger directions around an ideal midpoint (`0.5`)
//! rather than hunger/energy's single direction, so each onset point
//! here is expressed as a *distance from 0.5*
//! (`cold_onset_distance_from_ideal` / `hot_onset_distance_from_ideal`),
//! not an absolute hunger/energy-style threshold.
//!
//! This module reuses [`crate::metabolism::DeficitCurve`] rather than
//! defining an equivalent type: it was already `pub` and its damage
//! formula (`coefficient * depth^exponent`) is exactly what this
//! module needs too, so a parallel type would just be duplication.
//! Its `damage_for` method was private to `metabolism`; it is now
//! `pub(crate)` so this sibling module can call it.
//!
//! **Placeholder, uncalibrated defaults**: unlike `MetabolicConfig`'s
//! defaults (tuned to a documented realistic starvation/exhaustion
//! window), [`ThermalConfig::default`]'s onset distances and curve
//! constants are *not* calibrated to any real-world hypothermia/
//! hyperthermia timeline. Per `SPEC-thermal-and-shelter.md`'s Task
//! T1.1, that calibration is explicitly deferred to T1.3's live-wiring/
//! Plan-phase work, once ambient drift is real and there's a tick rate
//! to calibrate against. This module only has to prove the shape is
//! right: zero damage below onset, continuous nonlinear acceleration
//! above it, bounded output — same discipline as this project's other
//! recent uncalibrated-constant additions.

use crate::metabolism::DeficitCurve;
use crate::BiologicalState;

/// Body temperature's ideal midpoint. Matches `BiologicalState::
/// founder`'s default and the value `adjust_temperature`'s doc comment
/// calls "the ideal midpoint."
const IDEAL_TEMPERATURE: f32 = 0.5;

/// Onset points and curve shapes for hypothermia/hyperthermia-style
/// thermal damage. Each onset is a *distance from the ideal midpoint*
/// (`0.5`), since temperature has two symmetric danger directions
/// rather than hunger/energy's one.
#[derive(Debug, Clone, Copy)]
pub struct ThermalConfig {
    /// Distance below `0.5` at which cold damage begins to apply at
    /// all. E.g. `0.3` means damage begins once `temperature` falls
    /// strictly below `0.2`. Below the resulting onset, damage is
    /// exactly zero.
    pub cold_onset_distance_from_ideal: f32,
    pub cold_curve: DeficitCurve,
    /// Distance above `0.5` at which heat damage begins to apply at
    /// all. E.g. `0.3` means damage begins once `temperature` rises
    /// strictly above `0.8`.
    pub hot_onset_distance_from_ideal: f32,
    pub hot_curve: DeficitCurve,
}

impl Default for ThermalConfig {
    /// UNCALIBRATED placeholder (see module doc comment): both onset
    /// distances and both curves are symmetric placeholders proving
    /// the shape, not a tuned hypothermia/hyperthermia timeline. Real
    /// calibration is T1.3's job, once ambient drift exists to
    /// calibrate against.
    fn default() -> Self {
        Self {
            cold_onset_distance_from_ideal: 0.3,
            cold_curve: DeficitCurve {
                damage_coefficient: 0.0006,
                damage_exponent: 4.0,
            },
            hot_onset_distance_from_ideal: 0.3,
            hot_curve: DeficitCurve {
                damage_coefficient: 0.0006,
                damage_exponent: 4.0,
            },
        }
    }
}

/// Apply one tick of hypothermia/hyperthermia consequence. A no-op on
/// an already-dead individual. Too-cold and too-hot are independent
/// checks around the ideal midpoint (`0.5`) — only one can ever be
/// true at once (a value can't be both below the cold onset and above
/// the hot onset simultaneously when both onset distances are
/// positive), but they're checked the same two-step way
/// `apply_metabolic_consequences` checks starvation/exhaustion, for
/// architectural symmetry.
pub fn apply_thermal_consequences(biology: &mut BiologicalState, config: &ThermalConfig) {
    if !biology.is_alive() {
        return;
    }
    let temperature = biology.temperature();
    let cold_onset = IDEAL_TEMPERATURE - config.cold_onset_distance_from_ideal;
    if temperature < cold_onset {
        let span = cold_onset.max(f32::EPSILON);
        let depth = (cold_onset - temperature) / span;
        let _ = biology.adjust_health(-config.cold_curve.damage_for(depth));
    }
    if biology.is_alive() {
        let temperature = biology.temperature();
        let hot_onset = IDEAL_TEMPERATURE + config.hot_onset_distance_from_ideal;
        if temperature > hot_onset {
            let span = (1.0 - hot_onset).max(f32::EPSILON);
            let depth = (temperature - hot_onset) / span;
            let _ = biology.adjust_health(-config.hot_curve.damage_for(depth));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn temperature_at_or_below_cold_onset_boundary_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        let cold_onset = IDEAL_TEMPERATURE - config.cold_onset_distance_from_ideal;
        state
            .adjust_temperature(cold_onset - IDEAL_TEMPERATURE)
            .unwrap();
        assert_eq!(state.temperature(), cold_onset);
        for _ in 0..1000 {
            apply_thermal_consequences(&mut state, &config);
        }
        assert_eq!(
            state.health(),
            1.0,
            "health must be untouched exactly at the cold onset"
        );
        assert!(state.is_alive());
    }

    #[test]
    fn temperature_at_or_above_hot_onset_boundary_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        let hot_onset = IDEAL_TEMPERATURE + config.hot_onset_distance_from_ideal;
        state
            .adjust_temperature(hot_onset - IDEAL_TEMPERATURE)
            .unwrap();
        assert_eq!(state.temperature(), hot_onset);
        for _ in 0..1000 {
            apply_thermal_consequences(&mut state, &config);
        }
        assert_eq!(
            state.health(),
            1.0,
            "health must be untouched exactly at the hot onset"
        );
        assert!(state.is_alive());
    }

    #[test]
    fn mild_cold_just_past_onset_produces_near_zero_damage() {
        // Depth 0.05 past onset must be negligible, not just "less
        // than the max case" — a direct numeric check, same as
        // metabolism.rs's `mild_hunger_just_past_onset_produces_near_zero_damage`.
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        let cold_onset = IDEAL_TEMPERATURE - config.cold_onset_distance_from_ideal;
        let span = cold_onset;
        state
            .adjust_temperature((cold_onset - 0.05 * span) - IDEAL_TEMPERATURE)
            .unwrap();
        apply_thermal_consequences(&mut state, &config);
        let damage = 1.0 - state.health();
        assert!(
            damage < 0.0001,
            "mild cold deficit should barely register, got damage {damage}"
        );
    }

    #[test]
    fn mild_heat_just_past_onset_produces_near_zero_damage() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        let hot_onset = IDEAL_TEMPERATURE + config.hot_onset_distance_from_ideal;
        let span = 1.0 - hot_onset;
        state
            .adjust_temperature((hot_onset + 0.05 * span) - IDEAL_TEMPERATURE)
            .unwrap();
        apply_thermal_consequences(&mut state, &config);
        let damage = 1.0 - state.health();
        assert!(
            damage < 0.0001,
            "mild heat deficit should barely register, got damage {damage}"
        );
    }

    #[test]
    fn cold_damage_accelerates_nonlinearly_with_deficit_depth() {
        // Same shape as metabolism.rs's
        // `damage_accelerates_nonlinearly_with_deficit_depth`: depth
        // 0.9 damage must be far more than 9x depth 0.1 damage, which
        // a flat/linear model would produce.
        let config = ThermalConfig::default();
        let low = config.cold_curve.damage_for(0.1);
        let high = config.cold_curve.damage_for(0.9);
        assert!(low > 0.0, "a nonzero depth must produce nonzero damage");
        assert!(
            high > low * 9.0 * 2.0,
            "expected super-linear acceleration: depth 0.9 damage ({high}) should be \
             far more than 9x depth 0.1 damage ({low}), was only {}x",
            high / low
        );
    }

    #[test]
    fn hot_damage_accelerates_nonlinearly_with_deficit_depth() {
        let config = ThermalConfig::default();
        let low = config.hot_curve.damage_for(0.1);
        let high = config.hot_curve.damage_for(0.9);
        assert!(low > 0.0, "a nonzero depth must produce nonzero damage");
        assert!(
            high > low * 9.0 * 2.0,
            "expected super-linear acceleration: depth 0.9 damage ({high}) should be \
             far more than 9x depth 0.1 damage ({low}), was only {}x",
            high / low
        );
    }

    #[test]
    fn sustained_max_cold_eventually_kills_and_temperature_stays_bounded_throughout() {
        // Proves the shape (eventually fatal, bounded) with today's
        // placeholder constants — NOT a claim about a calibrated
        // real-world hypothermia timeline; see module doc comment and
        // T1.3.
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        state.adjust_temperature(-1.0).unwrap(); // force to minimum (0.0)
        assert_eq!(state.temperature(), 0.0);
        let mut ticks = 0;
        while state.is_alive() && ticks < 10_000 {
            apply_thermal_consequences(&mut state, &config);
            assert!(
                (0.0..=1.0).contains(&state.temperature()),
                "temperature left its valid range at tick {ticks}"
            );
            ticks += 1;
        }
        assert!(
            !state.is_alive(),
            "sustained maximum cold must eventually be fatal under the current curve"
        );
    }

    #[test]
    fn sustained_max_heat_eventually_kills_and_temperature_stays_bounded_throughout() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = ThermalConfig::default();
        state.adjust_temperature(1.0).unwrap(); // force to maximum (1.0)
        assert_eq!(state.temperature(), 1.0);
        let mut ticks = 0;
        while state.is_alive() && ticks < 10_000 {
            apply_thermal_consequences(&mut state, &config);
            assert!(
                (0.0..=1.0).contains(&state.temperature()),
                "temperature left its valid range at tick {ticks}"
            );
            ticks += 1;
        }
        assert!(
            !state.is_alive(),
            "sustained maximum heat must eventually be fatal under the current curve"
        );
    }

    #[test]
    fn a_dead_individual_is_left_unchanged_by_thermal_consequences() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        let config = ThermalConfig::default();
        let temperature_before = state.temperature();
        apply_thermal_consequences(&mut state, &config);
        assert_eq!(state.health(), 0.0);
        assert_eq!(state.temperature(), temperature_before);
    }
}
