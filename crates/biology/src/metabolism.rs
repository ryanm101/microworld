//! Translates prolonged hunger/exhaustion into health damage.
//!
//! [`BiologicalState`] on its own only clamps `hunger`/`energy` to
//! `[0.0, 1.0]` — reaching an extreme does nothing by itself (see
//! `lib.rs`'s module doc). Without this module, nothing can ever die
//! of starvation or exhaustion, only old age: "no guaranteed survival"
//! (SPEC-survival-learning.md) would be false in practice. This module
//! is the missing coupling, applied once per tick by the caller.

use crate::BiologicalState;

/// Thresholds and per-tick damage rates for starvation/exhaustion.
#[derive(Debug, Clone, Copy)]
pub struct MetabolicConfig {
    /// Hunger at or above this level starts damaging health each tick.
    pub starvation_hunger_threshold: f32,
    pub starvation_health_damage_per_tick: f32,
    /// Energy at or below this level starts damaging health each tick.
    pub exhaustion_energy_threshold: f32,
    pub exhaustion_health_damage_per_tick: f32,
}

impl Default for MetabolicConfig {
    fn default() -> Self {
        Self {
            starvation_hunger_threshold: 0.95,
            starvation_health_damage_per_tick: 0.01,
            exhaustion_energy_threshold: 0.05,
            exhaustion_health_damage_per_tick: 0.01,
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
    if biology.hunger() >= config.starvation_hunger_threshold {
        let _ = biology.adjust_health(-config.starvation_health_damage_per_tick);
    }
    if biology.is_alive() && biology.energy() <= config.exhaustion_energy_threshold {
        let _ = biology.adjust_health(-config.exhaustion_health_damage_per_tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn sustained_starvation_eventually_kills_even_with_zero_other_damage() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        state.adjust_hunger(1.0).unwrap(); // force to the starvation threshold
        for _ in 0..200 {
            if !state.is_alive() {
                break;
            }
            apply_metabolic_consequences(&mut state, &config);
        }
        assert!(
            !state.is_alive(),
            "sustained hunger at the starvation threshold must eventually be fatal, \
             otherwise 'survival' is unmeasurable regardless of brain quality"
        );
    }

    #[test]
    fn sustained_exhaustion_eventually_kills_even_with_zero_hunger() {
        let mut state = BiologicalState::founder(Sex::Female);
        let config = MetabolicConfig::default();
        state.adjust_energy(-1.0).unwrap(); // force to <= exhaustion threshold
        for _ in 0..200 {
            if !state.is_alive() {
                break;
            }
            apply_metabolic_consequences(&mut state, &config);
        }
        assert!(
            !state.is_alive(),
            "sustained exhaustion must eventually be fatal on its own"
        );
    }

    #[test]
    fn hunger_below_the_starvation_threshold_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        state
            .adjust_hunger(config.starvation_hunger_threshold - 0.1)
            .unwrap();
        for _ in 0..1000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert_eq!(
            state.health(),
            1.0,
            "health must be untouched below the threshold"
        );
        assert!(state.is_alive());
    }

    #[test]
    fn energy_above_the_exhaustion_threshold_never_damages_health() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = MetabolicConfig::default();
        // energy starts at 1.0, well above the 0.05 exhaustion threshold
        for _ in 0..1000 {
            apply_metabolic_consequences(&mut state, &config);
        }
        assert_eq!(state.health(), 1.0);
        assert!(state.is_alive());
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
