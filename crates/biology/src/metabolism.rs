//! Translates prolonged hunger into a shrinking `energy_capacity`
//! ceiling — SPEC-energy-and-nutrition.md's two-tier model.
//!
//! [`BiologicalState`] on its own only clamps `hunger`/`energy_capacity`
//! to `[0.0, 1.0]` — reaching an extreme does nothing by itself (see
//! `lib.rs`'s module doc). Without this module, nothing can ever die of
//! starvation, only old age: "no guaranteed survival"
//! (SPEC-survival-learning.md) would be false in practice. This module
//! is the missing coupling, applied once per tick by the caller.
//!
//! **Formerly drove `health` damage directly from both hunger and
//! energy deficits** (two independent curves, each capable of
//! independently zeroing `health`). SPEC-energy-and-nutrition.md
//! replaced that with a single mechanism: sustained hunger past onset
//! now drains [`BiologicalState::energy_capacity`] — the food-governed
//! ceiling on current `energy` — instead of draining `health` directly.
//! `energy_capacity` reaching exactly `0.0` is itself the fatal event
//! (via [`BiologicalState::adjust_energy_capacity`]'s own direct death
//! trigger), not a further step of health damage. The old energy-deficit
//! ("exhaustion") branch is **retired entirely, not replaced**: `Rest`
//! now actively restores `energy` toward whatever ceiling
//! `energy_capacity` currently allows (see
//! `simulation_core::apply_tick_biology`'s Rest-restoration step), so
//! momentary low `energy` is reversible by resting and therefore cannot
//! be allowed to kill directly — see `DeathCause::Exhaustion`'s own doc
//! comment in `chronicle` for why the enum variant itself is kept
//! (historical narration/frontend compatibility) even though nothing in
//! this codebase can produce it anymore. `MetabolicConfig::exhaustion_onset_energy`/
//! `exhaustion_curve` are kept on the config struct purely for API
//! compatibility with code that still reads them as plain values
//! (`applications/experiment-runner`'s own diagnostics) — this module's
//! own function no longer consults them for anything.
//!
//! **The capacity-depletion curve itself is a continuous, accelerating
//! curve**, reusing [`DeficitCurve`]'s existing shape:
//! `damage = coefficient * deficit_depth^exponent`, where
//! `deficit_depth` is hunger normalized 0..1 from the configured onset
//! point to the extreme (hunger = 1.0). Mild deficit barely registers;
//! sustained deep deficit compounds quickly — the same shape this
//! module used for the pre-this-spec health-damage curve, now retargeted
//! at `energy_capacity`; see `docs/mechanics/biology.md` for the
//! historical calibration rationale this shape itself traces back to.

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

/// Onset points and curve shapes for starvation (capacity depletion).
/// `exhaustion_onset_energy`/`exhaustion_curve` are kept, unused by
/// [`apply_metabolic_consequences`] itself, purely so code outside this
/// module that still reads them as plain config values (e.g.
/// `applications/experiment-runner`'s own danger-zone diagnostics)
/// keeps compiling and reading a meaningful onset point — see this
/// module's doc comment for why the behavior they used to drive was
/// retired, not replaced.
#[derive(Debug, Clone, Copy)]
pub struct MetabolicConfig {
    /// Hunger level at which starvation (capacity) damage begins to
    /// apply at all. Below this, damage is exactly zero — not "a
    /// different, smaller amount," genuinely none.
    pub starvation_onset_hunger: f32,
    /// Shape of the curve draining `energy_capacity` once hunger
    /// crosses [`starvation_onset_hunger`](Self::starvation_onset_hunger)
    /// — see this module's doc comment for why this now targets
    /// `energy_capacity`, not `health`.
    pub starvation_curve: DeficitCurve,
    /// Energy level at or below which the old, now-retired exhaustion
    /// mechanism used to begin damaging health. No longer consulted by
    /// [`apply_metabolic_consequences`] — see this module's doc comment.
    pub exhaustion_onset_energy: f32,
    /// See [`exhaustion_onset_energy`](Self::exhaustion_onset_energy)'s
    /// doc comment — also no longer consulted.
    pub exhaustion_curve: DeficitCurve,
}

impl Default for MetabolicConfig {
    /// `starvation_curve`'s `damage_coefficient`/`damage_exponent`
    /// values are unchanged from this struct's pre-energy-and-nutrition
    /// calibration (originally chosen so sustained maximum hunger drove
    /// *health* to zero in ~1,650-2,000 ticks, inside a realistic 1-3
    /// week starvation window under this project's illustrative
    /// 10-min/tick reference) — reused as this spec's own starting
    /// placeholder for draining `energy_capacity` instead, on the same
    /// "same curve shape, different target field" reasoning
    /// `thermal::apply_thermal_consequences` already uses for its own
    /// reuse of this exact curve type. Re-measured, not just assumed
    /// unchanged: `sustained_max_starvation_eventually_kills_within_a_
    /// realistic_window` (below) confirms this still lands inside the
    /// same realistic window now that it targets a different field, and
    /// the real `region-node` survival-margin canary
    /// (`a_majority_of_founders_survive_past_the_tick_window_that_
    /// previously_killed_them_all`) still passes with comfortable
    /// margin against this value — see that test's own call site for
    /// the measured numbers. `exhaustion_onset_energy`/`exhaustion_curve`
    /// keep their pre-existing values unchanged too, purely for the API-
    /// compatibility reason this struct's own doc comment gives.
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

/// Apply one tick of starvation consequence: sustained hunger past
/// [`MetabolicConfig::starvation_onset_hunger`] drains
/// [`BiologicalState::energy_capacity`] (never `health` directly — see
/// this module's doc comment for why the old direct-health-damage
/// starvation branch, and the old energy-deficit "exhaustion" branch,
/// were both retired). A no-op on an already-dead individual.
/// `energy_capacity` reaching exactly `0.0` here kills the individual
/// immediately, via [`BiologicalState::adjust_energy_capacity`]'s own
/// direct death trigger — this function does not need, and does not
/// have, any separate death-handling of its own.
pub fn apply_metabolic_consequences(biology: &mut BiologicalState, config: &MetabolicConfig) {
    if !biology.is_alive() {
        return;
    }
    let hunger = biology.hunger();
    if hunger > config.starvation_onset_hunger {
        let span = (1.0 - config.starvation_onset_hunger).max(f32::EPSILON);
        let depth = (hunger - config.starvation_onset_hunger) / span;
        let _ = biology.adjust_energy_capacity(-config.starvation_curve.damage_for(depth));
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
        assert_eq!(
            state.energy_capacity(),
            0.0,
            "death from sustained hunger must be via energy_capacity reaching zero, \
             not via health"
        );
        assert_eq!(
            state.health(),
            1.0,
            "health must stay untouched by starvation under the new model — only \
             energy_capacity absorbs this damage"
        );
        assert!(
            (1_000..=2_500).contains(&ticks),
            "expected death inside the realistic ~1-3 week starvation window \
             (~1,000-2,500 ticks under the project's illustrative 10-min/tick \
             reference), took {ticks}"
        );
    }

    #[test]
    fn sustained_zero_energy_no_longer_kills_directly() {
        // SPEC-energy-and-nutrition.md retires the old "exhaustion"
        // direct-health-damage branch entirely: momentary low `energy`
        // is always `Rest`-reversible, so it must never be able to kill
        // on its own anymore, no matter how long it's sustained — only
        // `energy_capacity` reaching zero can.
        let mut state = BiologicalState::founder(Sex::Female);
        let config = MetabolicConfig::default();
        state.adjust_energy(-1.0).unwrap(); // force to zero energy
        assert_eq!(state.energy(), 0.0);
        for _ in 0..5_000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert!(
            state.is_alive(),
            "sustained zero energy, with hunger untouched, must never be fatal by itself"
        );
        assert_eq!(state.health(), 1.0);
        assert_eq!(state.energy_capacity(), 1.0);
    }

    #[test]
    fn hunger_at_or_below_onset_never_depletes_energy_capacity() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        state.adjust_hunger(config.starvation_onset_hunger).unwrap();
        for _ in 0..1000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert_eq!(
            state.energy_capacity(),
            1.0,
            "energy_capacity must be untouched at or below onset"
        );
        assert_eq!(state.health(), 1.0, "health must never be touched by this mechanism");
        assert!(state.is_alive());
    }

    #[test]
    fn mild_hunger_just_past_onset_produces_near_zero_capacity_damage() {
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
        let damage = 1.0 - state.energy_capacity();
        assert!(
            damage < 0.0001,
            "mild deficit should barely register, got damage {damage}"
        );
        assert_eq!(state.health(), 1.0);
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
        assert_eq!(state.energy_capacity(), 1.0);
    }

    #[test]
    fn a_dead_individual_is_left_unchanged() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        let config = MetabolicConfig::default();
        apply_metabolic_consequences(&mut state, &config);
        assert_eq!(state.health(), 0.0);
        assert_eq!(state.energy_capacity(), 1.0);
    }
}
