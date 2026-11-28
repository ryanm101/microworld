//! A persisted, abstract maritime transit — the only way to cross open
//! water between regions, deliberately slow and gated by real physics.
//!
//! What this module is NOT: an inventory system, a boat-building
//! mechanic, or a travel-to-region command. Embarking requires an
//! already-existing [`materials::MaterialProperties`] (wherever it came
//! from — out of scope here) that physically supports the traveler's
//! mass per [`crate::buoyancy`]; nothing here grants that object or the
//! knowledge of how to build one. Once embarked, transit advances a
//! fixed distance per call — there is no "arrive instantly" path. The
//! caller's own tick loop is responsible for continuing to apply
//! ordinary biological drives (hunger/thirst/fatigue/injury/death, via
//! `crates/biology`) to the traveler for every tick spent in transit;
//! this module only tracks progress toward the destination, it does
//! not duplicate biology's state.

use identifiers::RegionId;
use materials::MaterialProperties;

use crate::buoyancy::max_supported_load;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EmbarkError {
    #[error("vessel cannot support the traveler's mass: capacity {capacity}, needed {needed}")]
    InsufficientBuoyancy {
        capacity: OrderedF32,
        needed: OrderedF32,
    },
}

/// A thin wrapper so `f32` (no `Eq`) can appear in an `Eq` error enum,
/// matching the pattern already established in `materials::properties`.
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

/// Progress of one individual's crossing. Serializable so it survives
/// a checkpoint — a world paused mid-crossing must resume mid-crossing,
/// not teleport the traveler or silently cancel the attempt.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MaritimeTransit {
    destination: RegionId,
    total_distance: f32,
    remaining_distance: f32,
}

impl MaritimeTransit {
    /// Attempt to embark on a crossing of `total_distance` toward
    /// `destination`, using `vessel` to support `traveler_mass`.
    /// Rejected outright if the vessel can't support the traveler —
    /// this is the one and only gate; there is no separate
    /// "can I even attempt this" knowledge check because none exists.
    pub fn embark(
        destination: RegionId,
        total_distance: f32,
        vessel: &MaterialProperties,
        traveler_mass: f32,
        buoyancy_config: &crate::buoyancy::BuoyancyConfig,
    ) -> Result<Self, EmbarkError> {
        let capacity = max_supported_load(vessel, buoyancy_config);
        if capacity < traveler_mass {
            return Err(EmbarkError::InsufficientBuoyancy {
                capacity: OrderedF32(capacity),
                needed: OrderedF32(traveler_mass),
            });
        }
        Ok(Self {
            destination,
            total_distance,
            remaining_distance: total_distance,
        })
    }

    pub fn destination(&self) -> RegionId {
        self.destination
    }

    pub fn has_arrived(&self) -> bool {
        self.remaining_distance <= 0.0
    }

    /// Advance the crossing by `speed` (distance per call — the
    /// caller's tick loop decides how often to call this, and must
    /// keep applying ordinary biological drives to the traveler in
    /// the meantime). Returns `true` if this call completed the
    /// crossing. A no-op, returning `false`, once already arrived —
    /// repeated calls after arrival don't overshoot into negative
    /// progress or re-trigger anything.
    pub fn advance(&mut self, speed: f32) -> bool {
        if self.has_arrived() {
            return false;
        }
        self.remaining_distance = (self.remaining_distance - speed.max(0.0)).max(0.0);
        self.has_arrived()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buoyancy::BuoyancyConfig;

    fn seaworthy_raft() -> MaterialProperties {
        // volume=10, buoyancy=1.0 -> buoyant_force=10.0, mass=2.0 -> capacity=8.0
        MaterialProperties::new(2.0, 10.0, 1.0, 0.0, 1.0, 1.0).unwrap()
    }

    fn unseaworthy_plank() -> MaterialProperties {
        // volume=1, buoyancy=0.1 -> buoyant_force=0.1, mass=1.0 -> capacity=0.0
        MaterialProperties::new(1.0, 1.0, 1.0, 0.0, 0.1, 1.0).unwrap()
    }

    #[test]
    fn embarking_with_insufficient_buoyancy_is_rejected_not_silently_allowed() {
        let result = MaritimeTransit::embark(
            RegionId::new(5),
            100.0,
            &unseaworthy_plank(),
            /* traveler_mass */ 50.0,
            &BuoyancyConfig::default(),
        );
        assert!(matches!(
            result,
            Err(EmbarkError::InsufficientBuoyancy { .. })
        ));
    }

    #[test]
    fn embarking_with_sufficient_buoyancy_succeeds() {
        let result = MaritimeTransit::embark(
            RegionId::new(5),
            100.0,
            &seaworthy_raft(),
            /* traveler_mass */ 5.0,
            &BuoyancyConfig::default(),
        );
        assert!(result.is_ok());
        assert!(!result.unwrap().has_arrived());
    }

    #[test]
    fn transit_never_arrives_instantly_it_requires_repeated_advancement() {
        let mut transit = MaritimeTransit::embark(
            RegionId::new(5),
            100.0,
            &seaworthy_raft(),
            5.0,
            &BuoyancyConfig::default(),
        )
        .unwrap();
        assert!(!transit.has_arrived());
        for _ in 0..9 {
            assert!(
                !transit.advance(10.0),
                "must not arrive before covering the full distance"
            );
        }
        assert!(
            transit.advance(10.0),
            "must arrive exactly when the full distance is covered"
        );
        assert!(transit.has_arrived());
    }

    #[test]
    fn advancing_past_arrival_never_overshoots_or_re_triggers() {
        let mut transit = MaritimeTransit::embark(
            RegionId::new(5),
            10.0,
            &seaworthy_raft(),
            5.0,
            &BuoyancyConfig::default(),
        )
        .unwrap();
        assert!(transit.advance(1000.0));
        assert!(transit.has_arrived());
        // calling advance again after arrival is a no-op, not an error or a re-arrival signal
        assert!(!transit.advance(1000.0));
        assert!(transit.has_arrived());
    }

    #[test]
    fn negative_speed_never_moves_a_traveler_backward() {
        let mut transit = MaritimeTransit::embark(
            RegionId::new(5),
            10.0,
            &seaworthy_raft(),
            5.0,
            &BuoyancyConfig::default(),
        )
        .unwrap();
        transit.advance(-1000.0);
        assert!(
            !transit.has_arrived(),
            "a negative speed must not advance progress at all, not move it backward past arrival"
        );
    }
}
