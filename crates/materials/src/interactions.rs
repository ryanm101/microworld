//! Physical interactions that derive new properties from existing ones.
//! The formulas here ARE the physical law — see
//! `docs/mechanics/materials.md` for the reasoning behind each one.

use crate::properties::MaterialProperties;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InteractionError {
    #[error("separation fraction must be in the open interval (0, 1), got {0}")]
    InvalidFraction(crate::properties::OrderedF32),
}

/// Combine two objects into one. Mass and volume are conserved
/// (additive); density is re-derived from the new mass/volume rather
/// than combined directly, so it can never drift out of sync.
/// Hardness/sharpness take the max of the inputs (an attached sharp
/// edge stays sharp regardless of what it's attached to). Durability
/// takes the min (a composite is only as durable as its weakest
/// constituent). Buoyancy is volume-weighted (it is an intensive
/// property, like density, not an extensive one like mass).
pub fn combine(a: MaterialProperties, b: MaterialProperties) -> MaterialProperties {
    let mass = a.mass + b.mass;
    let volume = a.volume + b.volume;
    let buoyancy = if volume > 0.0 {
        (a.buoyancy * a.volume + b.buoyancy * b.volume) / volume
    } else {
        0.0
    };
    MaterialProperties {
        mass,
        volume,
        density: if volume > 0.0 { mass / volume } else { 0.0 },
        hardness: a.hardness.max(b.hardness),
        sharpness: a.sharpness.max(b.sharpness),
        buoyancy,
        durability: a.durability.min(b.durability),
    }
}

/// Split one object into two proportional parts. `fraction` is how
/// much of the extensive properties (mass/volume) the FIRST returned
/// part receives; the second gets the remainder. Intensive properties
/// (density/hardness/sharpness/buoyancy/durability) are preserved on
/// both parts — breaking a rock in half yields two pieces of the same
/// rock, not two different materials.
///
/// This is NOT the inverse of `combine`: a composite's parts, once
/// combined, lose their individual identities (see `combine`'s
/// max/min/weighted-average composition) — separating a combined
/// object back apart does not recover the original two inputs. It
/// recovers two proportional pieces of whatever the composite became.
pub fn separate(
    object: MaterialProperties,
    fraction: f32,
) -> Result<(MaterialProperties, MaterialProperties), InteractionError> {
    if !(fraction.is_finite() && fraction > 0.0 && fraction < 1.0) {
        return Err(InteractionError::InvalidFraction(
            crate::properties::OrderedF32(fraction),
        ));
    }
    let first = MaterialProperties {
        mass: object.mass * fraction,
        volume: object.volume * fraction,
        ..object
    };
    let second = MaterialProperties {
        mass: object.mass * (1.0 - fraction),
        volume: object.volume * (1.0 - fraction),
        ..object
    };
    Ok((first, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(
        mass: f32,
        volume: f32,
        hardness: f32,
        sharpness: f32,
        buoyancy: f32,
        durability: f32,
    ) -> MaterialProperties {
        MaterialProperties::new(mass, volume, hardness, sharpness, buoyancy, durability).unwrap()
    }

    #[test]
    fn combine_conserves_mass_and_volume() {
        let a = props(2.0, 1.0, 1.0, 1.0, 0.0, 1.0);
        let b = props(3.0, 4.0, 1.0, 1.0, 0.0, 1.0);
        let c = combine(a, b);
        assert_eq!(c.mass, 5.0);
        assert_eq!(c.volume, 5.0);
        assert_eq!(c.density, 1.0);
    }

    #[test]
    fn combine_takes_max_hardness_and_sharpness() {
        let dull_heavy = props(10.0, 10.0, 2.0, 0.1, 0.0, 5.0);
        let sharp_light = props(0.5, 0.5, 1.0, 9.0, 0.0, 2.0);
        let c = combine(dull_heavy, sharp_light);
        assert_eq!(c.hardness, 2.0);
        assert_eq!(c.sharpness, 9.0);
    }

    #[test]
    fn combine_takes_min_durability_weakest_link() {
        let sturdy = props(1.0, 1.0, 1.0, 1.0, 0.0, 9.0);
        let fragile = props(1.0, 1.0, 1.0, 1.0, 0.0, 0.5);
        let c = combine(sturdy, fragile);
        assert_eq!(c.durability, 0.5);
    }

    #[test]
    fn combine_fragile_near_zero_durability_never_goes_negative_or_nan() {
        let a = props(1.0, 1.0, 1.0, 1.0, 0.0, 0.0);
        let b = props(1.0, 1.0, 1.0, 1.0, 0.0, 100.0);
        let c = combine(a, b);
        assert!(c.durability.is_finite());
        assert!(c.durability >= 0.0);
        assert_eq!(c.durability, 0.0);
    }

    #[test]
    fn combine_buoyancy_is_volume_weighted_not_simple_average() {
        // a is 9x the volume of b, so the combined buoyancy should sit
        // much closer to a's buoyancy than a plain (a+b)/2 average would.
        let a = props(9.0, 9.0, 1.0, 1.0, 1.0, 1.0);
        let b = props(1.0, 1.0, 1.0, 1.0, -1.0, 1.0);
        let c = combine(a, b);
        // weighted: (1*9 + -1*1) / 10 = 0.8, not (1 + -1)/2 = 0.0
        assert!((c.buoyancy - 0.8).abs() < 1e-6);
    }

    #[test]
    fn separate_conserves_mass_and_volume_across_both_parts() {
        let whole = props(10.0, 4.0, 3.0, 2.0, 0.5, 7.0);
        let (first, second) = separate(whole, 0.25).unwrap();
        assert!((first.mass + second.mass - whole.mass).abs() < 1e-6);
        assert!((first.volume + second.volume - whole.volume).abs() < 1e-6);
        assert_eq!(first.mass, 2.5);
        assert_eq!(second.mass, 7.5);
    }

    #[test]
    fn separate_preserves_intensive_properties_on_both_parts() {
        let whole = props(10.0, 4.0, 3.0, 2.0, 0.5, 7.0);
        let (first, second) = separate(whole, 0.6).unwrap();
        for part in [first, second] {
            assert_eq!(part.hardness, whole.hardness);
            assert_eq!(part.sharpness, whole.sharpness);
            assert_eq!(part.buoyancy, whole.buoyancy);
            assert_eq!(part.durability, whole.durability);
        }
    }

    #[test]
    fn separate_rejects_fraction_outside_open_unit_interval() {
        let whole = props(1.0, 1.0, 1.0, 1.0, 0.0, 1.0);
        assert!(separate(whole, 0.0).is_err());
        assert!(separate(whole, 1.0).is_err());
        assert!(separate(whole, -0.1).is_err());
        assert!(separate(whole, 1.1).is_err());
        assert!(separate(whole, f32::NAN).is_err());
    }
}
