//! Wires `materials::processing`'s effort-reduction law into a real
//! biological consequence: performing a processing-type action with a
//! sharper tool costs strictly less energy than doing it with a duller
//! one, or with no tool at all.
//!
//! This is the whole of SPEC-materials-exploration.md's Success
//! Criterion 2 ("a sharp stone reduces processing effort") made real
//! and measurable — not a design assertion. What this module does
//! *not* do: give an individual's brain any way to choose, hold, or
//! discover a tool. That requires an inventory/held-item concept this
//! project doesn't have yet; this module only provides the physical
//! law a future inventory-aware tick loop would call into. See
//! `docs/mechanics/materials.md` for the scope boundary.

use crate::{BiologicalState, DeadIndividualError};
use materials::{apply_effort_multiplier, MaterialProperties, ProcessingEffortConfig};

/// Deduct the energy cost of a processing-type action (e.g. preparing
/// food before `Ingest`), scaled down if `tool` is `Some` and sharp.
/// `tool == None` is exactly equivalent to a tool with `sharpness ==
/// 0.0` — the full, undiscounted `base_energy_cost` is paid.
pub fn apply_processing_cost(
    biology: &mut BiologicalState,
    base_energy_cost: f32,
    tool: Option<&MaterialProperties>,
    config: &ProcessingEffortConfig,
) -> Result<(), DeadIndividualError> {
    let sharpness = tool.map(|t| t.sharpness).unwrap_or(0.0);
    let actual_cost = apply_effort_multiplier(base_energy_cost, sharpness, config);
    biology.adjust_energy(-actual_cost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    fn sharp_stone() -> MaterialProperties {
        MaterialProperties::new(1.0, 0.5, 5.0, 8.0, 0.0, 6.0).unwrap()
    }

    fn dull_stone() -> MaterialProperties {
        MaterialProperties::new(1.0, 0.5, 5.0, 0.2, 0.0, 6.0).unwrap()
    }

    #[test]
    fn processing_with_a_sharp_tool_leaves_more_energy_than_with_no_tool() {
        let config = ProcessingEffortConfig::default();
        let base_cost = 0.1;

        let mut with_tool = BiologicalState::founder(Sex::Male);
        apply_processing_cost(&mut with_tool, base_cost, Some(&sharp_stone()), &config).unwrap();

        let mut without_tool = BiologicalState::founder(Sex::Male);
        apply_processing_cost(&mut without_tool, base_cost, None, &config).unwrap();

        assert!(
            with_tool.energy() > without_tool.energy(),
            "a sharp tool must leave the individual with strictly more energy \
             remaining than performing the same action with no tool: \
             with_tool={}, without_tool={}",
            with_tool.energy(),
            without_tool.energy()
        );
    }

    #[test]
    fn a_sharper_tool_costs_less_energy_than_a_duller_one() {
        let config = ProcessingEffortConfig::default();
        let base_cost = 0.1;

        let mut with_sharp = BiologicalState::founder(Sex::Male);
        apply_processing_cost(&mut with_sharp, base_cost, Some(&sharp_stone()), &config).unwrap();

        let mut with_dull = BiologicalState::founder(Sex::Male);
        apply_processing_cost(&mut with_dull, base_cost, Some(&dull_stone()), &config).unwrap();

        assert!(
            with_sharp.energy() > with_dull.energy(),
            "sharper tool must cost less energy than a duller one"
        );
    }

    #[test]
    fn no_tool_costs_exactly_the_base_cost_not_a_free_discount() {
        let config = ProcessingEffortConfig::default();
        let base_cost = 0.1;

        let mut state = BiologicalState::founder(Sex::Male);
        apply_processing_cost(&mut state, base_cost, None, &config).unwrap();

        assert_eq!(
            state.energy(),
            1.0 - base_cost,
            "no tool must pay the full base cost, no implicit discount"
        );
    }

    #[test]
    fn applying_a_processing_cost_to_a_dead_individual_is_rejected() {
        let config = ProcessingEffortConfig::default();
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());

        let result = apply_processing_cost(&mut state, 0.1, Some(&sharp_stone()), &config);
        assert!(result.is_err());
    }
}
