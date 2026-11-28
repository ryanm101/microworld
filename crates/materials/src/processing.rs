//! A real discovery pathway: sharper tools reduce processing effort.
//!
//! This is the physical law behind SPEC-materials-exploration.md's
//! Success Criterion 2 example ("a sharp stone reduces processing
//! effort"). It is deliberately a general-purpose effort multiplier,
//! not hardcoded to any one action — anything whose cost is expressed
//! as a base effort value can be scaled by a tool's sharpness.

/// Curve parameters for how sharpness reduces effort. At `sharpness ==
/// 0.0` (no tool, or a maximally blunt one) the multiplier is exactly
/// `1.0` — no free discount. As sharpness increases, the multiplier
/// falls monotonically toward `floor_multiplier`, which bounds how much
/// effort a tool can ever save (effort can never reach zero — there is
/// always some irreducible cost).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessingEffortConfig {
    /// The multiplier's lower bound as sharpness → ∞. Must be in `(0.0, 1.0]`.
    pub floor_multiplier: f32,
    /// How quickly the multiplier approaches the floor as sharpness
    /// increases. Higher = a given sharpness saves more effort sooner.
    pub sharpness_scale: f32,
}

impl Default for ProcessingEffortConfig {
    fn default() -> Self {
        Self {
            floor_multiplier: 0.2,
            sharpness_scale: 1.0,
        }
    }
}

/// `1.0` at `sharpness == 0.0`, falling monotonically toward
/// `config.floor_multiplier` as sharpness increases. Negative sharpness
/// is treated as zero (no tool does better than a nonsensical one, but
/// never worse than no tool at all).
pub fn effort_multiplier(sharpness: f32, config: &ProcessingEffortConfig) -> f32 {
    let sharpness = sharpness.max(0.0);
    let floor = config.floor_multiplier;
    floor + (1.0 - floor) / (1.0 + config.sharpness_scale * sharpness)
}

/// Scale a base effort/cost value by a tool's sharpness. `sharpness ==
/// 0.0` (or `None` passed as sharpness by a caller with no tool)
/// returns `base_effort` unchanged.
pub fn apply_effort_multiplier(
    base_effort: f32,
    sharpness: f32,
    config: &ProcessingEffortConfig,
) -> f32 {
    base_effort * effort_multiplier(sharpness, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_sharpness_applies_no_discount() {
        let config = ProcessingEffortConfig::default();
        assert_eq!(effort_multiplier(0.0, &config), 1.0);
        assert_eq!(apply_effort_multiplier(10.0, 0.0, &config), 10.0);
    }

    #[test]
    fn negative_sharpness_is_treated_as_zero_not_as_a_bonus() {
        let config = ProcessingEffortConfig::default();
        assert_eq!(
            effort_multiplier(-5.0, &config),
            effort_multiplier(0.0, &config)
        );
    }

    #[test]
    fn higher_sharpness_strictly_reduces_effort() {
        let config = ProcessingEffortConfig::default();
        let dull = apply_effort_multiplier(1.0, 0.5, &config);
        let sharp = apply_effort_multiplier(1.0, 5.0, &config);
        let sharper = apply_effort_multiplier(1.0, 50.0, &config);
        assert!(
            sharp < dull,
            "a sharper tool must cost strictly less effort than a duller one"
        );
        assert!(
            sharper < sharp,
            "effort must keep decreasing (toward the floor) as sharpness keeps increasing"
        );
    }

    #[test]
    fn effort_never_drops_below_the_configured_floor_even_at_extreme_sharpness() {
        let config = ProcessingEffortConfig {
            floor_multiplier: 0.3,
            sharpness_scale: 1.0,
        };
        let multiplier = effort_multiplier(1_000_000.0, &config);
        assert!(
            multiplier >= config.floor_multiplier,
            "multiplier {multiplier} must never fall below the floor {}",
            config.floor_multiplier
        );
        assert!(
            (multiplier - config.floor_multiplier).abs() < 0.001,
            "at extreme sharpness the multiplier should converge to the floor"
        );
    }
}
