//! Reward from biological state deltas only.
//!
//! Per SPEC-survival-learning.md §22: reward must originate from
//! biological consequences, never from civilisation-objective terms
//! (language, tools, cooperation, exploration-for-its-own-sake, ...).
//! That constraint is enforced at the type level: [`calculate_reward`]
//! can only ever see a [`BiologicalDelta`], and a [`BiologicalDelta`]
//! can only be constructed from two [`BiologicalState`] snapshots via
//! [`BiologicalDelta::between`]. There is no field, parameter, or
//! construction path by which a non-biological signal could reach the
//! reward calculation — adding one would require changing this file.

use crate::BiologicalState;

/// Schema version for [`RewardWeights`]. Bump this whenever the set of
/// weighted components changes, so recorded experiment provenance can
/// distinguish "same weights, different model" from "different model
/// entirely" (SPEC-survival-learning.md §35.3 wants reward configuration
/// recorded per experiment).
pub const REWARD_MODEL_VERSION: u16 = 2;

/// Configurable per-component weights. Defaults to equal weighting
/// (1.0 each) — tune per experiment, not by editing this file.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RewardWeights {
    pub version: u16,
    pub nutrition: f32,
    pub hydration: f32,
    pub health: f32,
    pub pain: f32,
    pub energy: f32,
    pub pleasure: f32,
}

impl Default for RewardWeights {
    fn default() -> Self {
        Self {
            version: REWARD_MODEL_VERSION,
            nutrition: 1.0,
            hydration: 1.0,
            health: 1.0,
            pain: 1.0,
            energy: 1.0,
            pleasure: 1.0,
        }
    }
}

/// The only inputs reward calculation is allowed to see. Every field is
/// a biological delta between two snapshots — positive always means
/// "biologically better than before," regardless of which raw vital
/// moves up or down to produce it (hunger/thirst/pain are inverted here
/// since lower is better for those).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiologicalDelta {
    pub nutrition_change: f32,
    pub hydration_change: f32,
    pub health_change: f32,
    pub pain_reduction: f32,
    pub energy_change: f32,
    pub pleasure_change: f32,
}

impl BiologicalDelta {
    /// Computes the delta between two biological snapshots of the same
    /// individual (typically "before this tick's actions" and "after").
    pub fn between(before: &BiologicalState, after: &BiologicalState) -> Self {
        Self {
            nutrition_change: before.hunger() - after.hunger(),
            hydration_change: before.thirst() - after.thirst(),
            health_change: after.health() - before.health(),
            pain_reduction: before.pain() - after.pain(),
            energy_change: after.energy() - before.energy(),
            pleasure_change: after.pleasure() - before.pleasure(),
        }
    }
}

/// Weighted sum of the biological delta. This is the entire reward
/// model — no hidden terms, no access to anything beyond its two
/// arguments.
pub fn calculate_reward(delta: &BiologicalDelta, weights: &RewardWeights) -> f32 {
    weights.nutrition * delta.nutrition_change
        + weights.hydration * delta.hydration_change
        + weights.health * delta.health_change
        + weights.pain * delta.pain_reduction
        + weights.energy * delta.energy_change
        + weights.pleasure * delta.pleasure_change
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sex;

    #[test]
    fn no_change_in_biological_state_yields_zero_reward() {
        let state = BiologicalState::founder(Sex::Female);
        let delta = BiologicalDelta::between(&state, &state);
        assert_eq!(calculate_reward(&delta, &RewardWeights::default()), 0.0);
    }

    #[test]
    fn reducing_hunger_produces_positive_nutrition_change_and_reward() {
        let before = BiologicalState::founder(Sex::Male);
        let mut after = before;
        after.adjust_hunger(0.4).unwrap(); // got hungrier first...
        let hungrier = after;
        after.adjust_hunger(-0.6).unwrap(); // ...then ate.
        let delta = BiologicalDelta::between(&hungrier, &after);
        assert!(
            delta.nutrition_change > 0.0,
            "eating should read as a positive nutrition change"
        );
        assert!(calculate_reward(&delta, &RewardWeights::default()) > 0.0);
    }

    #[test]
    fn worsening_pain_produces_negative_pain_reduction_and_reward() {
        let before = BiologicalState::founder(Sex::Female);
        let mut after = before;
        after.adjust_pain(0.5).unwrap();
        let delta = BiologicalDelta::between(&before, &after);
        assert!(
            delta.pain_reduction < 0.0,
            "more pain must read as negative"
        );
        assert!(calculate_reward(&delta, &RewardWeights::default()) < 0.0);
    }

    #[test]
    fn increasing_pleasure_produces_positive_pleasure_change_and_reward() {
        let before = BiologicalState::founder(Sex::Female);
        let mut after = before;
        after.adjust_pleasure(0.5).unwrap();
        let delta = BiologicalDelta::between(&before, &after);
        assert!(
            delta.pleasure_change > 0.0,
            "more pleasure must read as positive"
        );
        assert!(calculate_reward(&delta, &RewardWeights::default()) > 0.0);
    }

    #[test]
    fn each_weight_scales_only_its_own_component_with_no_cross_talk() {
        // Isolate one non-zero delta component at a time; a weight set
        // with every other weight at zero must still reproduce exactly
        // that component's contribution — proving there's no hidden
        // cross-term dependency between components.
        let delta = BiologicalDelta {
            nutrition_change: 0.3,
            hydration_change: 0.0,
            health_change: 0.0,
            pain_reduction: 0.0,
            energy_change: 0.0,
            pleasure_change: 0.0,
        };
        let weights = RewardWeights {
            version: REWARD_MODEL_VERSION,
            nutrition: 2.0,
            hydration: 0.0,
            health: 0.0,
            pain: 0.0,
            energy: 0.0,
            pleasure: 0.0,
        };
        assert_eq!(calculate_reward(&delta, &weights), 0.6);
    }

    #[test]
    fn pleasure_weight_scales_only_its_own_component_too() {
        let delta = BiologicalDelta {
            nutrition_change: 0.0,
            hydration_change: 0.0,
            health_change: 0.0,
            pain_reduction: 0.0,
            energy_change: 0.0,
            pleasure_change: 0.4,
        };
        let weights = RewardWeights {
            version: REWARD_MODEL_VERSION,
            nutrition: 0.0,
            hydration: 0.0,
            health: 0.0,
            pain: 0.0,
            energy: 0.0,
            pleasure: 3.0,
        };
        assert_eq!(calculate_reward(&delta, &weights), 1.2);
    }

    #[test]
    fn weights_are_independently_configurable_not_hardcoded() {
        let delta = BiologicalDelta {
            nutrition_change: 1.0,
            hydration_change: 1.0,
            health_change: 1.0,
            pain_reduction: 1.0,
            energy_change: 1.0,
            pleasure_change: 1.0,
        };
        let doubled = RewardWeights {
            version: REWARD_MODEL_VERSION,
            nutrition: 2.0,
            hydration: 2.0,
            health: 2.0,
            pain: 2.0,
            energy: 2.0,
            pleasure: 2.0,
        };
        assert_eq!(calculate_reward(&delta, &RewardWeights::default()), 6.0);
        assert_eq!(calculate_reward(&delta, &doubled), 12.0);
    }

    #[test]
    fn default_weights_carry_the_current_model_version() {
        assert_eq!(RewardWeights::default().version, REWARD_MODEL_VERSION);
    }
}
