//! Brain genome: a heritable description of a brain's architecture and
//! hyperparameters (SPEC-cognitive-evolution.md §24.3).
//!
//! Distinct from `genome::Genome` (biological trait genes, SPEC
//! §25) — that crate is explicitly scoped to phenotype traits
//! (strength, endurance, fertility, ...) and never touches cognition.
//! A brain genome describes *what kind of mind* an individual has
//! (architecture, learning hyperparameters, structural genes), not its
//! body. The two are independent heritable concerns, recombined and
//! mutated separately, so this lives in its own crate rather than
//! being bolted onto `genome` or onto any single `crates/brain/*`
//! architecture crate.
//!
//! This module is representation only. Structural mutation (SPEC §24.4,
//! Phase C5) and cognitive energy cost (SPEC §24.8, Phase C6) are
//! separate, later concerns that will operate *on* a [`BrainGenome`] —
//! they are not implemented here.

use brain_api::BrainArchitecture;

/// One neuron's heritable bias gene. Minimal placeholder shape: enough
/// for C5's future structural mutation to add/remove/reference by
/// `id`, without this phase needing to interpret what a neuron *does*
/// (that's each architecture crate's own internal representation —
/// this genome only has to be rich enough to *describe* it).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NeuronGene {
    pub id: u32,
    pub bias: f32,
}

/// One connection's heritable weight gene, with an enabled/disabled bit
/// (NEAT-style — a disabled connection is retained but inactive, so a
/// future mutation can re-enable it rather than losing the gene).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConnectionGene {
    pub from_neuron: u32,
    pub to_neuron: u32,
    pub weight: f32,
    pub enabled: bool,
}

/// Valid ranges for every scalar hyperparameter gene. Configurable so
/// an experiment can widen/narrow the space mutation (C5) is allowed to
/// explore, without recompiling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrainGenomeBounds {
    pub learning_rate: (f32, f32),
    pub discount_factor: (f32, f32),
    pub exploration_rate: (f32, f32),
    pub plasticity: (f32, f32),
    pub min_memory_capacity: u32,
    pub max_memory_capacity: u32,
}

impl Default for BrainGenomeBounds {
    fn default() -> Self {
        Self {
            learning_rate: (0.0, 1.0),
            discount_factor: (0.0, 1.0),
            exploration_rate: (0.0, 1.0),
            plasticity: (0.0, 1.0),
            min_memory_capacity: 1,
            max_memory_capacity: 1_000_000,
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum BrainGenomeError {
    #[error("{field} = {value} is outside the valid range {min}..={max}")]
    OutOfRange {
        field: &'static str,
        value: f32,
        min: f32,
        max: f32,
    },
    #[error("memory_capacity = {value} is outside the valid range {min}..={max}")]
    MemoryCapacityOutOfRange { value: u32, min: u32, max: u32 },
}

/// A heritable description of a brain: which architecture, and the
/// hyperparameter/structural genes that configure it. Serializable for
/// checkpointing and for passing between parents during reproduction.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrainGenome {
    pub architecture: BrainArchitecture,
    pub learning_rate: f32,
    pub discount_factor: f32,
    pub exploration_rate: f32,
    pub memory_capacity: u32,
    pub plasticity: f32,
    pub neuron_genes: Vec<NeuronGene>,
    pub connection_genes: Vec<ConnectionGene>,
}

impl BrainGenome {
    /// Construct a genome, validating every scalar against `bounds`.
    /// Rejects out-of-range values rather than silently clamping them —
    /// a genome that violates its own declared bounds is a bug to
    /// surface, not a value to quietly correct.
    ///
    /// Takes `self`-shaped fields via a pre-built `BrainGenome` (bounds
    /// are checked, not enforced by the type system) rather than a long
    /// positional argument list — callers build the struct with normal
    /// field syntax, then validate it here.
    pub fn new(candidate: Self, bounds: &BrainGenomeBounds) -> Result<Self, BrainGenomeError> {
        // Same shape of check, four times (field name, candidate value,
        // (min, max) from bounds) — looped rather than repeated inline so
        // adding a future scalar gene is a one-line addition here instead
        // of another copy-pasted `check_range` call.
        for (field, value, (min, max)) in [
            (
                "learning_rate",
                candidate.learning_rate,
                bounds.learning_rate,
            ),
            (
                "discount_factor",
                candidate.discount_factor,
                bounds.discount_factor,
            ),
            (
                "exploration_rate",
                candidate.exploration_rate,
                bounds.exploration_rate,
            ),
            ("plasticity", candidate.plasticity, bounds.plasticity),
        ] {
            check_range(field, value, min, max)?;
        }
        if candidate.memory_capacity < bounds.min_memory_capacity
            || candidate.memory_capacity > bounds.max_memory_capacity
        {
            return Err(BrainGenomeError::MemoryCapacityOutOfRange {
                value: candidate.memory_capacity,
                min: bounds.min_memory_capacity,
                max: bounds.max_memory_capacity,
            });
        }
        Ok(candidate)
    }
}

fn check_range(
    field: &'static str,
    value: f32,
    min: f32,
    max: f32,
) -> Result<(), BrainGenomeError> {
    if value.is_finite() && value >= min && value <= max {
        Ok(())
    } else {
        Err(BrainGenomeError::OutOfRange {
            field,
            value,
            min,
            max,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(
        architecture: BrainArchitecture,
        learning_rate: f32,
        discount_factor: f32,
        exploration_rate: f32,
        memory_capacity: u32,
        plasticity: f32,
    ) -> BrainGenome {
        BrainGenome {
            architecture,
            learning_rate,
            discount_factor,
            exploration_rate,
            memory_capacity,
            plasticity,
            neuron_genes: vec![NeuronGene { id: 0, bias: 0.0 }],
            connection_genes: vec![ConnectionGene {
                from_neuron: 0,
                to_neuron: 1,
                weight: 0.3,
                enabled: true,
            }],
        }
    }

    fn valid_genome() -> BrainGenome {
        BrainGenome::new(
            candidate(BrainArchitecture::Tabular, 0.1, 0.9, 0.2, 1000, 0.5),
            &BrainGenomeBounds::default(),
        )
        .expect("valid genome should construct")
    }

    #[test]
    fn a_genome_within_bounds_constructs_successfully() {
        let genome = valid_genome();
        assert_eq!(genome.architecture, BrainArchitecture::Tabular);
        assert_eq!(genome.neuron_genes.len(), 1);
        assert_eq!(genome.connection_genes.len(), 1);
    }

    #[test]
    fn learning_rate_above_the_upper_bound_is_rejected() {
        let result = BrainGenome::new(
            candidate(BrainArchitecture::Linear, 1.5, 0.9, 0.2, 100, 0.5),
            &BrainGenomeBounds::default(),
        );
        assert_eq!(
            result,
            Err(BrainGenomeError::OutOfRange {
                field: "learning_rate",
                value: 1.5,
                min: 0.0,
                max: 1.0,
            })
        );
    }

    #[test]
    fn negative_discount_factor_is_rejected() {
        let result = BrainGenome::new(
            candidate(BrainArchitecture::FeedForward, 0.1, -0.1, 0.2, 100, 0.5),
            &BrainGenomeBounds::default(),
        );
        assert!(matches!(
            result,
            Err(BrainGenomeError::OutOfRange {
                field: "discount_factor",
                ..
            })
        ));
    }

    #[test]
    fn non_finite_exploration_rate_is_rejected_not_silently_accepted() {
        let result = BrainGenome::new(
            candidate(BrainArchitecture::Recurrent, 0.1, 0.9, f32::NAN, 100, 0.5),
            &BrainGenomeBounds::default(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn zero_memory_capacity_is_rejected_given_a_minimum_of_one() {
        let result = BrainGenome::new(
            candidate(BrainArchitecture::Tabular, 0.1, 0.9, 0.2, 0, 0.5),
            &BrainGenomeBounds::default(),
        );
        assert_eq!(
            result,
            Err(BrainGenomeError::MemoryCapacityOutOfRange {
                value: 0,
                min: 1,
                max: 1_000_000
            })
        );
    }

    #[test]
    fn widened_bounds_accept_a_value_the_default_would_reject() {
        let wide = BrainGenomeBounds {
            learning_rate: (0.0, 10.0),
            ..BrainGenomeBounds::default()
        };
        let result = BrainGenome::new(
            candidate(BrainArchitecture::Linear, 5.0, 0.9, 0.2, 100, 0.5),
            &wide,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn serde_round_trip_is_exact() {
        let genome = valid_genome();
        let bytes = postcard::to_allocvec(&genome).expect("serialize");
        let restored: BrainGenome = postcard::from_bytes(&bytes).expect("deserialize");
        assert_eq!(genome, restored);
    }
}
