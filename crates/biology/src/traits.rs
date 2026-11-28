//! Inherited physical/behavioral traits (SPEC-survival-learning.md
//! §18.2). All normalized fields are clamped to 0.0..=1.0 on
//! construction; `lifespan_ticks` is a tick count, clamped to a
//! configurable positive range instead.

/// Inherited characteristics. Cognitive-architecture traits
/// (learning rate, memory capacity, etc. as they pertain to brains) are
/// deliberately out of scope here — this crate only covers the
/// biological side; the `brain`/`genome` crates own cognitive genes.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Traits {
    pub strength: f32,
    pub endurance: f32,
    pub movement_speed: f32,
    pub sensory_acuity: f32,
    pub curiosity: f32,
    pub aggression: f32,
    pub sociability: f32,
    pub risk_tolerance: f32,
    pub metabolic_efficiency: f32,
    pub lifespan_ticks: f32,
    pub fertility: f32,
}

/// Minimum/maximum lifespan, in simulation ticks, a founder may be
/// assigned. An arbitrary but documented starting calibration.
pub const MIN_LIFESPAN_TICKS: f32 = 20_000.0;
pub const MAX_LIFESPAN_TICKS: f32 = 100_000.0;

impl Traits {
    /// Build a trait set from raw values, clamping every field into its
    /// valid range rather than panicking on out-of-range input — traits
    /// come from randomized generation and genetic recombination, both
    /// of which can overshoot before clamping.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        strength: f32,
        endurance: f32,
        movement_speed: f32,
        sensory_acuity: f32,
        curiosity: f32,
        aggression: f32,
        sociability: f32,
        risk_tolerance: f32,
        metabolic_efficiency: f32,
        lifespan_ticks: f32,
        fertility: f32,
    ) -> Self {
        Self {
            strength: strength.clamp(0.0, 1.0),
            endurance: endurance.clamp(0.0, 1.0),
            movement_speed: movement_speed.clamp(0.0, 1.0),
            sensory_acuity: sensory_acuity.clamp(0.0, 1.0),
            curiosity: curiosity.clamp(0.0, 1.0),
            aggression: aggression.clamp(0.0, 1.0),
            sociability: sociability.clamp(0.0, 1.0),
            risk_tolerance: risk_tolerance.clamp(0.0, 1.0),
            metabolic_efficiency: metabolic_efficiency.clamp(0.0, 1.0),
            lifespan_ticks: lifespan_ticks.clamp(MIN_LIFESPAN_TICKS, MAX_LIFESPAN_TICKS),
            fertility: fertility.clamp(0.0, 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_inputs_are_clamped_not_rejected_or_passed_through() {
        let traits = Traits::new(5.0, -5.0, 0.5, 2.0, -1.0, 0.5, 0.5, 0.5, 0.5, 5.0, 0.5);
        assert_eq!(traits.strength, 1.0);
        assert_eq!(traits.endurance, 0.0);
        assert_eq!(traits.sensory_acuity, 1.0);
        assert_eq!(traits.curiosity, 0.0);
        assert_eq!(
            traits.lifespan_ticks, MIN_LIFESPAN_TICKS,
            "a lifespan input below the minimum must clamp up, not stay invalid"
        );
    }

    #[test]
    fn an_excessive_lifespan_clamps_down_to_the_maximum() {
        let traits = Traits::new(
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            1_000_000.0,
            0.5,
        );
        assert_eq!(traits.lifespan_ticks, MAX_LIFESPAN_TICKS);
    }

    #[test]
    fn in_range_values_pass_through_unchanged() {
        let traits = Traits::new(0.3, 0.4, 0.5, 0.6, 0.7, 0.2, 0.1, 0.9, 0.8, 50_000.0, 0.5);
        assert_eq!(traits.strength, 0.3);
        assert_eq!(traits.lifespan_ticks, 50_000.0);
    }
}
