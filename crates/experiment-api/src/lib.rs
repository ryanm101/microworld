//! Seeded experiment provenance recording (SPEC-survival-learning.md
//! Testing Strategy; source material §35.3 "Experimental provenance").
//!
//! The point of this crate is narrow: capture exactly what a scientific
//! comparison run (B5.3) needs to know two runs are actually comparable
//! — same seeds, same brain architecture, same reward model version,
//! same population size — as a single, equality-comparable,
//! serializable record. It does not run experiments itself.

use brain_api::BrainArchitecture;

/// Bump this if [`ExperimentProvenance`]'s fields change in a way that
/// would make an old serialized record ambiguous to interpret. Adding
/// a new field is itself normally not a breaking change for *this*
/// crate's own equality/serialization tests, but it is a signal to
/// anyone comparing records captured before vs. after the bump that
/// the comparison may not be apples-to-apples.
pub const PROVENANCE_VERSION: u16 = 1;

/// Everything that must match for two runs to be considered a fair
/// comparison. Deliberately does NOT include anything that varies
/// *within* a run (e.g. final tick count, outcome metrics) — this is
/// the "same experiment setup" record, not the result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExperimentProvenance {
    pub provenance_version: u16,
    pub world_seed: u64,
    /// One seed per region, in a fixed, deterministic order (the order
    /// regions are configured in, not a `HashMap` iteration order —
    /// SPEC-infrastructure.md §31 explicitly forbids hash-map iteration
    /// order as a source of non-determinism).
    pub region_seeds: Vec<u64>,
    pub brain_architecture: BrainArchitecture,
    pub reward_model_version: u16,
    pub founders_per_region: u32,
}

impl ExperimentProvenance {
    pub fn capture(
        world_seed: u64,
        region_seeds: Vec<u64>,
        brain_architecture: BrainArchitecture,
        founders_per_region: u32,
    ) -> Self {
        Self {
            provenance_version: PROVENANCE_VERSION,
            world_seed,
            region_seeds,
            brain_architecture,
            reward_model_version: biology::REWARD_MODEL_VERSION,
            founders_per_region,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(world_seed: u64, brain_architecture: BrainArchitecture) -> ExperimentProvenance {
        ExperimentProvenance::capture(world_seed, vec![1, 2, 3, 4, 5, 6], brain_architecture, 20)
    }

    #[test]
    fn identical_seed_and_config_produce_identical_provenance() {
        let a = sample(42, BrainArchitecture::Tabular);
        let b = sample(42, BrainArchitecture::Tabular);
        assert_eq!(a, b);
    }

    #[test]
    fn different_world_seed_produces_different_provenance() {
        let a = sample(42, BrainArchitecture::Tabular);
        let b = sample(43, BrainArchitecture::Tabular);
        assert_ne!(a, b);
    }

    #[test]
    fn different_brain_architecture_produces_different_provenance() {
        let a = sample(42, BrainArchitecture::Random);
        let b = sample(42, BrainArchitecture::Tabular);
        assert_ne!(a, b);
    }

    #[test]
    fn captures_the_current_reward_model_version_not_a_hardcoded_guess() {
        let p = sample(42, BrainArchitecture::Tabular);
        assert_eq!(p.reward_model_version, biology::REWARD_MODEL_VERSION);
    }

    #[test]
    fn provenance_round_trips_through_postcard_without_loss() {
        let original = sample(7, BrainArchitecture::Random);
        let bytes = postcard::to_allocvec(&original).expect("serialize");
        let decoded: ExperimentProvenance = postcard::from_bytes(&bytes).expect("deserialize");
        assert_eq!(original, decoded);
    }

    #[test]
    fn region_seed_order_is_preserved_not_sorted_or_hashed() {
        let p = ExperimentProvenance::capture(
            1,
            vec![9, 1, 5, 2, 8, 3],
            BrainArchitecture::Tabular,
            20,
        );
        assert_eq!(p.region_seeds, vec![9, 1, 5, 2, 8, 3]);
    }
}
