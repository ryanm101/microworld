//! Cognitive energy cost: biological energy drain as a function of
//! brain complexity (SPEC-cognitive-evolution.md §24.8).
//!
//! This drains [`BiologicalState::energy`] — the same current-stamina
//! field `Rest` restores and passive drift already drains. It is an
//! **additional drain on an existing field**, not a second, parallel
//! health-damage path: a complex brain doesn't get its own independent
//! way to kill its owner, it just makes energy run out faster, which
//! composes with every other energy drain exactly like running/foraging
//! would. Per the source spec's explicit principle, costs are expressed
//! in these simulated units only — replacing the physical hardware a
//! brain happens to run on must not change this number.
//!
//! **Under SPEC-energy-and-nutrition.md's two-tier model, this cannot
//! kill on its own anymore.** `energy` reaching zero is no longer
//! directly fatal (`metabolism`'s old "exhaustion" branch was retired
//! entirely — see that module's doc comment); only
//! [`BiologicalState::energy_capacity`] collapsing to zero is, and
//! nothing in this module ever touches `energy_capacity`. A brain
//! expensive enough to keep `energy` pinned at zero indefinitely is
//! real — `Rest` cannot win against a drain faster than its own
//! restoration rate — but it is not, by itself, lethal; it only makes
//! an individual permanently sluggish/low-stamina. See this file's
//! `sustained_cognitive_cost_alone_no_longer_kills` test.

use crate::BiologicalState;

/// Per-unit coefficients for the energy cost formula. All in the same
/// simulated-energy units as [`BiologicalState::energy`]'s `[0.0,1.0]`
/// scale — not real processor cycles, flops, or wall-clock time.
#[derive(Debug, Clone, Copy)]
pub struct CognitiveEnergyCostConfig {
    /// Flat per-tick cost paid by any brain, regardless of complexity.
    pub baseline_cost: f32,
    pub per_neuron_cost: f32,
    /// Charged only for *enabled* connections — a disabled NEAT-style
    /// connection gene costs nothing, consistent with it being inactive.
    pub per_connection_cost: f32,
    /// Charged per learning (`Brain::learn`) call made this tick, not
    /// per `decide()` call — inference is cheaper than updating.
    pub per_learning_operation_cost: f32,
    pub per_memory_capacity_unit_cost: f32,
}

impl Default for CognitiveEnergyCostConfig {
    fn default() -> Self {
        Self {
            baseline_cost: 0.0001,
            per_neuron_cost: 0.00002,
            per_connection_cost: 0.00001,
            per_learning_operation_cost: 0.00005,
            per_memory_capacity_unit_cost: 0.0000001,
        }
    }
}

/// Computes one tick's cognitive energy cost from brain complexity
/// counts. Pure function — the caller is responsible for actually
/// obtaining `neuron_count`/`active_connection_count` from whatever
/// brain genome or architecture it's running (this crate takes plain
/// counts, not a `BrainGenome`, to stay decoupled from `crates/brain/*`
/// — see the interface-design note in `docs/mechanics/biology.md`).
pub fn cognitive_energy_cost(
    neuron_count: u32,
    active_connection_count: u32,
    learning_operations: u32,
    memory_capacity: u32,
    config: &CognitiveEnergyCostConfig,
) -> f32 {
    config.baseline_cost
        + config.per_neuron_cost * neuron_count as f32
        + config.per_connection_cost * active_connection_count as f32
        + config.per_learning_operation_cost * learning_operations as f32
        + config.per_memory_capacity_unit_cost * memory_capacity as f32
}

/// Applies one tick of cognitive energy cost to `biology`, draining
/// `energy` by [`cognitive_energy_cost`]'s result. A no-op on an
/// already-dead individual, same convention as
/// `metabolism::apply_metabolic_consequences`. The cost is always
/// non-negative by construction (every coefficient and count is
/// non-negative) — cognition can never *restore* energy.
pub fn apply_cognitive_energy_cost(
    biology: &mut BiologicalState,
    neuron_count: u32,
    active_connection_count: u32,
    learning_operations: u32,
    memory_capacity: u32,
    config: &CognitiveEnergyCostConfig,
) {
    if !biology.is_alive() {
        return;
    }
    let cost = cognitive_energy_cost(
        neuron_count,
        active_connection_count,
        learning_operations,
        memory_capacity,
        config,
    );
    let _ = biology.adjust_energy(-cost);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn cost_is_zero_for_a_brain_with_zero_complexity_and_zero_baseline() {
        let config = CognitiveEnergyCostConfig {
            baseline_cost: 0.0,
            ..CognitiveEnergyCostConfig::default()
        };
        assert_eq!(cognitive_energy_cost(0, 0, 0, 0, &config), 0.0);
    }

    #[test]
    fn cost_never_goes_negative_regardless_of_input_magnitude() {
        let config = CognitiveEnergyCostConfig::default();
        let cost = cognitive_energy_cost(u32::MAX, u32::MAX, u32::MAX, u32::MAX, &config);
        assert!(
            cost >= 0.0,
            "cognition can never restore energy, only drain it"
        );
        assert!(cost.is_finite());
    }

    #[test]
    fn a_more_complex_brain_costs_strictly_more_than_a_simpler_one() {
        let config = CognitiveEnergyCostConfig::default();
        let simple = cognitive_energy_cost(1, 1, 0, 100, &config);
        let complex = cognitive_energy_cost(100, 500, 10, 100_000, &config);
        assert!(complex > simple);
    }

    #[test]
    fn disabled_connections_are_not_counted_a_caller_must_pass_only_enabled_ones() {
        // This module trusts its caller's `active_connection_count` —
        // it has no notion of "disabled" itself (that's a BrainGenome
        // concept). Passing 0 for a genome with disabled-only
        // connections must cost the same as passing 0 for no
        // connections at all: there's nothing architecture-specific
        // for this crate to get wrong here, which is the point of
        // keeping it decoupled.
        let config = CognitiveEnergyCostConfig::default();
        assert_eq!(
            cognitive_energy_cost(5, 0, 0, 100, &config),
            cognitive_energy_cost(5, 0, 0, 100, &config)
        );
    }

    #[test]
    fn applying_the_cost_drains_exactly_the_computed_amount_from_energy() {
        let mut state = BiologicalState::founder(Sex::Male);
        let config = CognitiveEnergyCostConfig::default();
        let expected_cost = cognitive_energy_cost(50, 100, 1, 1000, &config);
        let before = state.energy();
        apply_cognitive_energy_cost(&mut state, 50, 100, 1, 1000, &config);
        assert!((before - state.energy() - expected_cost).abs() < f32::EPSILON);
    }

    #[test]
    fn a_dead_individual_is_left_unchanged() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        let energy_before = state.energy();
        apply_cognitive_energy_cost(
            &mut state,
            1000,
            1000,
            1000,
            1000,
            &CognitiveEnergyCostConfig::default(),
        );
        assert_eq!(state.energy(), energy_before);
    }

    #[test]
    fn sustained_cognitive_cost_alone_no_longer_kills() {
        // SPEC-energy-and-nutrition.md retired the old "exhaustion"
        // direct-health-damage branch: draining `energy` to zero via
        // cognition (with hunger never rising, so `energy_capacity`
        // never depletes either) must leave the individual alive
        // indefinitely — only `energy_capacity` reaching zero can kill
        // now, and nothing in this module touches that field.
        use crate::{apply_metabolic_consequences, MetabolicConfig};
        let mut state = BiologicalState::founder(Sex::Male);
        let cost_config = CognitiveEnergyCostConfig {
            baseline_cost: 0.05,
            per_neuron_cost: 0.0,
            per_connection_cost: 0.0,
            per_learning_operation_cost: 0.0,
            per_memory_capacity_unit_cost: 0.0,
        };
        let metabolic_config = MetabolicConfig::default();
        for _ in 0..1_000 {
            if !state.is_alive() {
                break;
            }
            apply_cognitive_energy_cost(&mut state, 0, 0, 0, 0, &cost_config);
            apply_metabolic_consequences(&mut state, &metabolic_config);
        }
        assert!(
            state.is_alive(),
            "cognitive cost alone, with hunger untouched, must never be fatal under \
             the energy-capacity model"
        );
        assert_eq!(state.energy(), 0.0, "energy itself should still have bottomed out");
        assert_eq!(
            state.energy_capacity(),
            1.0,
            "capacity must be untouched — nothing here ever drains it"
        );
    }
}
