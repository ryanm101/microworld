//! Material properties: the data every physical object carries.
//!
//! Deliberately a plain data struct, not a lookup-by-kind table — see
//! `docs/mechanics/materials.md` for why.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MaterialProperties {
    pub mass: f32,
    pub volume: f32,
    pub density: f32,
    pub hardness: f32,
    pub sharpness: f32,
    pub buoyancy: f32,
    pub durability: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MaterialPropertiesError {
    #[error("mass must be finite and non-negative, got {0}")]
    InvalidMass(OrderedF32),
    #[error("volume must be finite and positive, got {0}")]
    InvalidVolume(OrderedF32),
    #[error("hardness must be finite and non-negative, got {0}")]
    InvalidHardness(OrderedF32),
    #[error("sharpness must be finite and non-negative, got {0}")]
    InvalidSharpness(OrderedF32),
    #[error("buoyancy must be finite, got {0}")]
    InvalidBuoyancy(OrderedF32),
    #[error("durability must be finite and non-negative, got {0}")]
    InvalidDurability(OrderedF32),
}

/// A thin wrapper so `f32` (which has no `Eq`) can appear in an `Eq` error enum.
#[derive(Debug, Clone, Copy)]
pub struct OrderedF32(pub f32);

impl std::fmt::Display for OrderedF32 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl PartialEq for OrderedF32 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}
impl Eq for OrderedF32 {}

impl MaterialProperties {
    /// Construct validated properties. `density` is derived from
    /// `mass`/`volume`, not taken as an independent input — storing it
    /// separately would let it drift out of sync with mass/volume after
    /// `combine`/`separate`, which is exactly the inconsistency this
    /// constructor exists to prevent.
    pub fn new(
        mass: f32,
        volume: f32,
        hardness: f32,
        sharpness: f32,
        buoyancy: f32,
        durability: f32,
    ) -> Result<Self, MaterialPropertiesError> {
        if !mass.is_finite() || mass < 0.0 {
            return Err(MaterialPropertiesError::InvalidMass(OrderedF32(mass)));
        }
        if !volume.is_finite() || volume <= 0.0 {
            return Err(MaterialPropertiesError::InvalidVolume(OrderedF32(volume)));
        }
        if !hardness.is_finite() || hardness < 0.0 {
            return Err(MaterialPropertiesError::InvalidHardness(OrderedF32(
                hardness,
            )));
        }
        if !sharpness.is_finite() || sharpness < 0.0 {
            return Err(MaterialPropertiesError::InvalidSharpness(OrderedF32(
                sharpness,
            )));
        }
        if !buoyancy.is_finite() {
            return Err(MaterialPropertiesError::InvalidBuoyancy(OrderedF32(
                buoyancy,
            )));
        }
        if !durability.is_finite() || durability < 0.0 {
            return Err(MaterialPropertiesError::InvalidDurability(OrderedF32(
                durability,
            )));
        }
        Ok(Self {
            mass,
            volume,
            density: mass / volume,
            hardness,
            sharpness,
            buoyancy,
            durability,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_properties_construct_with_derived_density() {
        let p = MaterialProperties::new(10.0, 5.0, 3.0, 1.0, 0.2, 8.0).unwrap();
        assert_eq!(p.mass, 10.0);
        assert_eq!(p.volume, 5.0);
        assert_eq!(p.density, 2.0);
        assert_eq!(p.hardness, 3.0);
        assert_eq!(p.sharpness, 1.0);
        assert_eq!(p.buoyancy, 0.2);
        assert_eq!(p.durability, 8.0);
    }

    #[test]
    fn negative_mass_is_rejected() {
        assert!(matches!(
            MaterialProperties::new(-1.0, 5.0, 1.0, 1.0, 0.0, 1.0),
            Err(MaterialPropertiesError::InvalidMass(_))
        ));
    }

    #[test]
    fn zero_or_negative_volume_is_rejected() {
        assert!(matches!(
            MaterialProperties::new(1.0, 0.0, 1.0, 1.0, 0.0, 1.0),
            Err(MaterialPropertiesError::InvalidVolume(_))
        ));
        assert!(matches!(
            MaterialProperties::new(1.0, -2.0, 1.0, 1.0, 0.0, 1.0),
            Err(MaterialPropertiesError::InvalidVolume(_))
        ));
    }

    #[test]
    fn nan_in_any_field_is_rejected_not_silently_propagated() {
        assert!(MaterialProperties::new(f32::NAN, 1.0, 1.0, 1.0, 0.0, 1.0).is_err());
        assert!(MaterialProperties::new(1.0, f32::NAN, 1.0, 1.0, 0.0, 1.0).is_err());
        assert!(MaterialProperties::new(1.0, 1.0, f32::NAN, 1.0, 0.0, 1.0).is_err());
        assert!(MaterialProperties::new(1.0, 1.0, 1.0, f32::NAN, 0.0, 1.0).is_err());
        assert!(MaterialProperties::new(1.0, 1.0, 1.0, 1.0, f32::NAN, 1.0).is_err());
        assert!(MaterialProperties::new(1.0, 1.0, 1.0, 1.0, 0.0, f32::NAN).is_err());
    }

    #[test]
    fn negative_buoyancy_is_allowed_dense_materials_sink() {
        // Buoyancy may legitimately be negative (dense materials sink) —
        // only non-finite buoyancy is rejected.
        assert!(MaterialProperties::new(1.0, 1.0, 1.0, 1.0, -0.5, 1.0).is_ok());
    }
}
