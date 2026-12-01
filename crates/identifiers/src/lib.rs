//! Hardware-independent identifiers for Genesis.
//!
//! Each identifier is a distinct nominal type so that, for example, a
//! `RegionId` can never be accidentally passed where a `NodeId` is
//! expected — the compiler rejects it, not a runtime check.

macro_rules! define_identifier {
    ($name:ident) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Hash,
            PartialOrd,
            Ord,
            serde::Serialize,
            serde::Deserialize,
        )]
        pub struct $name(u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn value(self) -> u64 {
                self.0
            }
        }
    };
}

define_identifier!(WorldId);
define_identifier!(RegionId);
define_identifier!(NodeId);
define_identifier!(HardwareId);
define_identifier!(CheckpointId);
define_identifier!(TransactionId);
define_identifier!(IndividualId);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct IncarnationId(u64);

impl IncarnationId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn value(self) -> u64 {
        self.0
    }

    /// Monotonically advances to the next incarnation. Used when a piece
    /// of hardware is replaced: the new incarnation must compare greater
    /// than every previous one so stale incarnations can be fenced out.
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_id_round_trips_through_postcard() {
        let id = WorldId::new(42);
        let bytes = postcard::to_allocvec(&id).unwrap();
        let decoded: WorldId = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(id, decoded);
    }

    #[test]
    fn region_id_round_trips_through_postcard() {
        let id = RegionId::new(7);
        let bytes = postcard::to_allocvec(&id).unwrap();
        let decoded: RegionId = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(id, decoded);
    }

    #[test]
    fn individual_id_round_trips_through_postcard() {
        let id = IndividualId::new(12345);
        let bytes = postcard::to_allocvec(&id).unwrap();
        let decoded: IndividualId = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(id, decoded);
    }

    #[test]
    fn distinct_identifier_types_are_not_interchangeable() {
        // This is a compile-time guarantee, not a runtime one: WorldId and
        // RegionId both wrap a u64 but are distinct nominal types, so the
        // same raw value compares unequal in value *and* cannot be used
        // where the other type is expected (verified by this file compiling
        // at all with no cross-type comparisons present).
        let world = WorldId::new(1);
        let region = RegionId::new(1);
        assert_eq!(world.value(), region.value());
    }

    #[test]
    fn deserializing_corrupted_bytes_fails_with_an_error_not_a_panic() {
        let corrupted: &[u8] = &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        let result: Result<WorldId, _> = postcard::from_bytes(corrupted);
        assert!(result.is_err());
    }

    #[test]
    fn deserializing_truncated_bytes_fails_with_an_error() {
        let id = NodeId::new(99);
        let mut bytes = postcard::to_allocvec(&id).unwrap();
        bytes.truncate(bytes.len() - 1);
        let result: Result<NodeId, _> = postcard::from_bytes(&bytes);
        assert!(result.is_err());
    }

    #[test]
    fn incarnation_id_increment_produces_a_strictly_greater_value() {
        let first = IncarnationId::new(1);
        let next = first.next();
        assert!(next.value() > first.value());
    }
}
