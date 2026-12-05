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
/// assigned. This is the knob for "how long-lived is this population" —
/// change `LifespanRange::default()` (or construct a custom one and use
/// `Traits::with_lifespan_range`) to recalibrate it per experiment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LifespanRange {
    pub min_ticks: f32,
    pub max_ticks: f32,
}

impl Default for LifespanRange {
    /// Human-scale calibration (60-90 years), at this project's
    /// 1-tick≈10-minute / 144-ticks≈1-day convention
    /// (`chronicle::digest::DAILY_TICKS`): 1 year ≈ 365.25 days ≈
    /// 52,596 ticks. Replaces the original 20,000-100,000 (≈4.6 months
    /// to ≈1.9 years) placeholder once `reproduction::FertilityConfig`'s
    /// gestation/maturity were recalibrated to the same human-scale
    /// convention — a short lifespan paired with 9-month gestation and
    /// a 16-year maturity age made no internal sense together.
    fn default() -> Self {
        Self {
            min_ticks: 60.0 * 52_596.0,
            max_ticks: 90.0 * 52_596.0,
        }
    }
}

impl Traits {
    /// Build a trait set from raw values using the default lifespan
    /// range. Equivalent to
    /// `Traits::with_lifespan_range(..., &LifespanRange::default())`.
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
        Self::with_lifespan_range(
            strength,
            endurance,
            movement_speed,
            sensory_acuity,
            curiosity,
            aggression,
            sociability,
            risk_tolerance,
            metabolic_efficiency,
            lifespan_ticks,
            fertility,
            &LifespanRange::default(),
        )
    }

    /// Build a trait set from raw values, clamping every normalized
    /// field into 0.0..=1.0 and `lifespan_ticks` into the given range —
    /// traits come from randomized generation and genetic
    /// recombination, both of which can overshoot before clamping.
    #[allow(clippy::too_many_arguments)]
    pub fn with_lifespan_range(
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
        lifespan_range: &LifespanRange,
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
            lifespan_ticks: lifespan_ticks
                .clamp(lifespan_range.min_ticks, lifespan_range.max_ticks),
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
            traits.lifespan_ticks,
            LifespanRange::default().min_ticks,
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
            10_000_000.0,
            0.5,
        );
        assert_eq!(traits.lifespan_ticks, LifespanRange::default().max_ticks);
    }

    #[test]
    fn in_range_values_pass_through_unchanged() {
        let traits = Traits::new(
            0.3,
            0.4,
            0.5,
            0.6,
            0.7,
            0.2,
            0.1,
            0.9,
            0.8,
            4_000_000.0,
            0.5,
        );
        assert_eq!(traits.strength, 0.3);
        assert_eq!(traits.lifespan_ticks, 4_000_000.0);
    }

    #[test]
    fn new_with_default_range_matches_with_lifespan_range_using_the_default() {
        let a = Traits::new(0.3, 0.4, 0.5, 0.6, 0.7, 0.2, 0.1, 0.9, 0.8, 50_000.0, 0.5);
        let b = Traits::with_lifespan_range(
            0.3,
            0.4,
            0.5,
            0.6,
            0.7,
            0.2,
            0.1,
            0.9,
            0.8,
            50_000.0,
            0.5,
            &LifespanRange::default(),
        );
        assert_eq!(
            a, b,
            "the config-struct refactor must not change default behavior"
        );
    }

    #[test]
    fn a_custom_lifespan_range_actually_changes_the_clamp_bounds() {
        let short_lived = LifespanRange {
            min_ticks: 100.0,
            max_ticks: 500.0,
        };
        let traits = Traits::with_lifespan_range(
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            50_000.0,
            0.5,
            &short_lived,
        );
        assert_eq!(
            traits.lifespan_ticks, 500.0,
            "a custom range must clamp differently from the default, proving it's a live knob"
        );
    }
}
