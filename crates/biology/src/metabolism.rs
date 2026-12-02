//! Translates prolonged hunger/exhaustion into health damage.
//!
//! [`BiologicalState`] on its own only clamps `hunger`/`energy` to
//! `[0.0, 1.0]` — reaching an extreme does nothing by itself (see
//! `lib.rs`'s module doc). Without this module, nothing can ever die
//! of starvation or exhaustion, only old age: "no guaranteed survival"
//! (SPEC-survival-learning.md) would be false in practice. This module
//! is the missing coupling, applied once per tick by the caller.
//!
//! **Replaces an earlier flat-linear-then-binary-threshold model**
//! (every tick either zero damage, or a fixed amount once a single
//! cutoff was crossed) with a continuous, accelerating curve:
//! `damage = coefficient * deficit_depth^exponent`, where
//! `deficit_depth` is normalized 0..1 from the configured onset point
//! to the extreme (hunger = 1.0, or energy = 0.0). Mild deficit barely
//! registers; sustained deep deficit compounds quickly. The old model's
//! defaults implied death by starvation in ~4 simulated days (using
//! this project's only real-time reference, the master design doc's
//! illustrative "1 tick ≈ 10 minutes") — several times faster than a
//! real human can die of pure starvation (roughly 1-3 weeks). The new
//! defaults target that realistic window; see `docs/mechanics/biology.md`
//! for the full calibration rationale.

use crate::BiologicalState;

/// Shape of one deficit-damage curve (starvation or exhaustion),
/// independent of where its onset point is — the onset lives on
/// [`MetabolicConfig`] since it's expressed in the same units as the
/// biological value it gates (hunger or energy), not as a depth.
#[derive(Debug, Clone, Copy)]
pub struct DeficitCurve {
    /// Damage per tick once `deficit_depth` reaches 1.0 (the extreme).
    pub damage_coefficient: f32,
    /// How sharply damage accelerates as depth increases past onset.
    /// Values > 1.0 keep mild deficit negligible while deep, sustained
    /// deficit becomes lethal quickly — a smooth curve, not a step.
    pub damage_exponent: f32,
}

impl DeficitCurve {
    /// `pub(crate)` rather than private: `thermal::apply_thermal_consequences`
    /// reuses this exact curve type and formula (see that module's doc
    /// comment for why it's the same shape rather than a parallel type).
    pub(crate) fn damage_for(&self, deficit_depth: f32) -> f32 {
        if deficit_depth <= 0.0 {
            return 0.0;
        }
        self.damage_coefficient * deficit_depth.clamp(0.0, 1.0).powf(self.damage_exponent)
    }
}

/// Onset points and curve shapes for starvation/exhaustion.
#[derive(Debug, Clone, Copy)]
pub struct MetabolicConfig {
    /// Hunger level at which starvation damage begins to apply at all.
    /// Below this, damage is exactly zero — not "a different, smaller
    /// amount," genuinely none.
    pub starvation_onset_hunger: f32,
    pub starvation_curve: DeficitCurve,
    /// Energy level at or below which exhaustion damage begins.
    pub exhaustion_onset_energy: f32,
    pub exhaustion_curve: DeficitCurve,
}

impl Default for MetabolicConfig {
    /// Calibrated so sustained maximum hunger (1.0, continuously) kills
    /// in ~1,650-2,000 ticks including ramp-up (roughly 11-14 simulated
    /// days under the project's illustrative 10-min/tick reference —
    /// inside the realistic 1-3 week starvation window), and sustained
    /// zero energy kills faster, in ~650-700 ticks of deep deficit
    /// (~4.5 simulated days) — faster than starvation, not a matter of
    /// hours.
    fn default() -> Self {
        Self {
            starvation_onset_hunger: 0.5,
            starvation_curve: DeficitCurve {
                damage_coefficient: 0.0006,
                damage_exponent: 4.0,
            },
            exhaustion_onset_energy: 0.3,
            exhaustion_curve: DeficitCurve {
                damage_coefficient: 0.0015,
                damage_exponent: 4.0,
            },
        }
    }
}

/// Apply one tick of starvation/exhaustion consequence. A no-op on an
/// already-dead individual. Starvation and exhaustion are independent
/// checks — both can land in the same tick.
pub fn apply_metabolic_consequences(biology: &mut BiologicalState, config: &MetabolicConfig) {
    if !biology.is_alive() {
        return;
    }
    let hunger = biology.hunger();
    if hunger > config.starvation_onset_hunger {
        let span = (1.0 - config.starvation_onset_hunger).max(f32::EPSILON);
        let depth = (hunger - config.starvation_onset_hunger) / span;
        let _ = biology.adjust_health(-config.starvation_curve.damage_for(depth));
    }
    if biology.is_alive() {
        let energy = biology.energy();
        if energy < config.exhaustion_onset_energy {
            let span = config.exhaustion_onset_energy.max(f32::EPSILON);
            let depth = (config.exhaustion_onset_energy - energy) / span;
            let _ = biology.adjust_health(-config.exhaustion_curve.damage_for(depth));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn sustained_max_starvation_eventually_kills_within_a_realistic_window() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        state.adjust_hunger(1.0).unwrap(); // force to max hunger
        let mut ticks = 0;
        while state.is_alive() && ticks < 3_000 {
            apply_metabolic_consequences(&mut state, &config);
            ticks += 1;
        }
        assert!(
            !state.is_alive(),
            "sustained maximum hunger must eventually be fatal, \
             otherwise 'survival' is unmeasurable regardless of brain quality"
        );
        assert!(
            (1_000..=2_500).contains(&ticks),
            "expected death inside the realistic ~1-3 week starvation window \
             (~1,000-2,500 ticks under the project's illustrative 10-min/tick \
             reference), took {ticks}"
        );
    }

    #[test]
    fn sustained_zero_energy_eventually_kills_faster_than_starvation() {
        let mut state = BiologicalState::founder(Sex::Female);
        let config = MetabolicConfig::default();
        state.adjust_energy(-1.0).unwrap(); // force to zero energy
        let mut ticks = 0;
        while state.is_alive() && ticks < 3_000 {
            apply_metabolic_consequences(&mut state, &config);
            ticks += 1;
        }
        assert!(
            !state.is_alive(),
            "sustained exhaustion must eventually be fatal on its own"
        );
        assert!(
            ticks < 1_000,
            "exhaustion should kill faster than starvation's ~1,000+ ticks, took {ticks}"
        );
    }

    #[test]
    fn hunger_at_or_below_onset_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        state.adjust_hunger(config.starvation_onset_hunger).unwrap();
        for _ in 0..1000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert_eq!(
            state.health(),
            1.0,
            "health must be untouched at or below onset"
        );
        assert!(state.is_alive());
    }

    #[test]
    fn energy_at_or_above_onset_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        // energy starts at 1.0, well above the 0.3 exhaustion onset
        for _ in 0..1000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert_eq!(state.health(), 1.0);
        assert!(state.is_alive());
    }

    #[test]
    fn mild_hunger_just_past_onset_produces_near_zero_damage() {
        // Deficit depth 0.05 (barely past onset) must be negligible,
        // not just "less than the max case" — a direct numeric check,
        // not a relative one.
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        let span = 1.0 - config.starvation_onset_hunger;
        state
            .adjust_hunger(config.starvation_onset_hunger + 0.05 * span)
            .unwrap();
        apply_metabolic_consequences(&mut state, &config);
        let damage = 1.0 - state.health();
        assert!(
            damage < 0.0001,
            "mild deficit should barely register, got damage {damage}"
        );
    }

    #[test]
    fn damage_accelerates_nonlinearly_with_deficit_depth() {
        // A curve, not a step: damage at depth 0.9 must be far more
        // than 9x damage at depth 0.1 (which a flat/linear model would
        // produce) — proving real acceleration, not just "more damage."
        let config = MetabolicConfig::default();
        let low = config.starvation_curve.damage_for(0.1);
        let high = config.starvation_curve.damage_for(0.9);
        assert!(low > 0.0, "a nonzero depth must produce nonzero damage");
        assert!(
            high > low * 9.0 * 2.0,
            "expected super-linear acceleration: depth 0.9 damage ({high}) should be \
             far more than 9x depth 0.1 damage ({low}), was only {}x",
            high / low
        );
    }

    #[test]
    fn regularly_fed_individuals_do_not_starve_over_a_long_run() {
        // A brain that always eats should keep hunger low enough that
        // starvation damage never triggers — proving the coupling is
        // conditional on actually being hungry, not an unconditional
        // health drain that would kill everyone regardless of behavior.
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        for _ in 0..5_000 {
            state.adjust_hunger(0.002).unwrap();
            state.adjust_hunger(-0.3).unwrap(); // simulates a successful Ingest every tick
            apply_metabolic_consequences(&mut state, &config);
        }
        assert!(
            state.is_alive(),
            "an individual that reliably eats should not starve"
        );
        assert_eq!(state.health(), 1.0);
    }

    #[test]
    fn a_dead_individual_is_left_unchanged() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        let config = MetabolicConfig::default();
        apply_metabolic_consequences(&mut state, &config);
        assert_eq!(state.health(), 0.0);
    }
}
