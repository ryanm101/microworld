//! Buoyancy and load capacity, derived from `materials::MaterialProperties`.
//!
//! No separate "vessel" type exists — a floating structure is just the
//! result of `materials::combine()`, same as any other combined object.
//! This module only adds the question "how much weight can this
//! support before it sinks," which `MaterialProperties` alone doesn't
//! answer (its `buoyancy` field is a material property, not a derived
//! capacity).

use materials::MaterialProperties;

/// Scales `volume * buoyancy` into an absolute load capacity. The
/// default of `1.0` treats `buoyancy` as already being in "supportable
/// mass per unit volume" units — tune this if `buoyancy` values are
/// calibrated on a different scale (e.g. relative to water density).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuoyancyConfig {
    pub displacement_constant: f32,
}

impl Default for BuoyancyConfig {
    fn default() -> Self {
        Self {
            displacement_constant: 1.0,
        }
    }
}

/// Whether `properties` can float at all (positive buoyancy). A
/// material with zero or negative buoyancy sinks under its own
/// weight — see [`max_supported_load`], which is `0.0` for these.
pub fn can_float(properties: &MaterialProperties) -> bool {
    properties.buoyancy > 0.0
}

/// The maximum additional mass this object can support while still
/// floating: the buoyant force from displacement, minus the object's
/// own weight. Never negative — an object that can't support its own
/// weight (or can't float at all) has a load capacity of exactly `0.0`,
/// not a negative number implying it actively drags other things down.
pub fn max_supported_load(properties: &MaterialProperties, config: &BuoyancyConfig) -> f32 {
    if !can_float(properties) {
        return 0.0;
    }
    let buoyant_force = properties.volume * properties.buoyancy * config.displacement_constant;
    (buoyant_force - properties.mass).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floats(buoyancy: f32, mass: f32, volume: f32) -> MaterialProperties {
        MaterialProperties::new(mass, volume, 1.0, 0.0, buoyancy, 1.0).unwrap()
    }

    #[test]
    fn negative_or_zero_buoyancy_can_never_float_or_support_any_load() {
        let config = BuoyancyConfig::default();
        let sinks = floats(-0.5, 1.0, 1.0);
        assert!(!can_float(&sinks));
        assert_eq!(max_supported_load(&sinks, &config), 0.0);

        let neutral = floats(0.0, 1.0, 1.0);
        assert!(!can_float(&neutral));
        assert_eq!(max_supported_load(&neutral, &config), 0.0);
    }

    #[test]
    fn a_buoyant_object_can_support_load_up_to_buoyant_force_minus_its_own_mass() {
        let config = BuoyancyConfig::default();
        // volume=10, buoyancy=1.0 -> buoyant_force=10.0; mass=2.0 -> capacity=8.0
        let raft = floats(1.0, 2.0, 10.0);
        assert!(can_float(&raft));
        assert_eq!(max_supported_load(&raft, &config), 8.0);
    }

    #[test]
    fn an_overweight_buoyant_object_has_zero_capacity_not_negative() {
        let config = BuoyancyConfig::default();
        // buoyant_force = 1.0 * 1.0 = 1.0, but mass = 5.0 -> would be negative
        let barely_floats_empty_but_too_heavy = floats(1.0, 5.0, 1.0);
        assert_eq!(
            max_supported_load(&barely_floats_empty_but_too_heavy, &config),
            0.0,
            "capacity must clamp at zero, never go negative"
        );
    }

    #[test]
    fn larger_buoyant_volume_supports_strictly_more_load() {
        let config = BuoyancyConfig::default();
        let small_raft = floats(1.0, 1.0, 5.0);
        let big_raft = floats(1.0, 1.0, 50.0);
        assert!(max_supported_load(&big_raft, &config) > max_supported_load(&small_raft, &config));
    }
}
