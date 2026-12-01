//! NEAT-inspired structural mutation operating on [`BrainGenome`]
//! (SPEC-cognitive-evolution.md §24.4). Every operator is a pure
//! function: genome + seeded RNG in, a new, always-bounds-valid
//! genome out. No operator can produce a genome that would fail
//! `BrainGenome::new`'s validation — perturbations are clamped into
//! `BrainGenomeBounds`, not left to fail and retry.
//!
//! Scope note: the source spec also lists "change activation
//! function" as a possible mutation. `BrainGenome` has no activation
//! field — `brain-feed-forward`/`brain-recurrent` currently hardcode
//! `tanh` with no per-genome choice exposed. Implementing that
//! mutation would mean inventing a field nothing reads yet, so it's
//! deliberately not built here. Add it once an architecture crate
//! actually consumes a per-genome activation choice.

use brain_api::Xorshift64Rng;
use brain_genome::{BrainGenome, BrainGenomeBounds, ConnectionGene, NeuronGene};

/// Bounds/magnitudes for mutation operators. Separate from
/// [`BrainGenomeBounds`] (which bounds a genome's *values*) — this
/// bounds how far a single mutation is allowed to move those values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MutationConfig {
    pub neuron_bias_range: (f32, f32),
    pub connection_weight_range: (f32, f32),
    /// Max absolute change applied to a scalar hyperparameter gene in
    /// one mutation call, before clamping into `BrainGenomeBounds`.
    pub hyperparameter_perturbation_magnitude: f32,
    /// Max absolute change (as a fraction of the current value) applied
    /// to `memory_capacity` in one mutation call.
    pub memory_capacity_perturbation_fraction: f32,
}

impl Default for MutationConfig {
    fn default() -> Self {
        Self {
            neuron_bias_range: (-1.0, 1.0),
            connection_weight_range: (-1.0, 1.0),
            hyperparameter_perturbation_magnitude: 0.05,
            memory_capacity_perturbation_fraction: 0.1,
        }
    }
}

fn next_in_range(rng: &mut Xorshift64Rng, min: f32, max: f32) -> f32 {
    min + rng.next_f32_unit() * (max - min)
}

fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(max)
}

/// Perturbs `current` by a random amount within `+-magnitude` and
/// clamps the result into `bound`. Shared by every scalar
/// hyperparameter in [`mutate_hyperparameters`] so the perturb-then-clamp
/// logic isn't repeated once per field.
fn perturb(rng: &mut Xorshift64Rng, current: f32, magnitude: f32, bound: (f32, f32)) -> f32 {
    clamp(current + next_in_range(rng, -magnitude, magnitude), bound.0, bound.1)
}

/// Adds one neuron gene with a fresh id (one past the current
/// maximum, or `0` if the genome has none yet) and a random bias
/// within `config.neuron_bias_range`.
pub fn add_neuron(
    genome: &BrainGenome,
    rng: &mut Xorshift64Rng,
    config: &MutationConfig,
) -> BrainGenome {
    let next_id = genome
        .neuron_genes
        .iter()
        .map(|n| n.id)
        .max()
        .map_or(0, |m| m + 1);
    let mut mutated = genome.clone();
    mutated.neuron_genes.push(NeuronGene {
        id: next_id,
        bias: next_in_range(rng, config.neuron_bias_range.0, config.neuron_bias_range.1),
    });
    mutated
}

/// Removes one randomly-chosen neuron gene, and every connection gene
/// that references it (as either endpoint) — a connection pointing at
/// a neuron that no longer exists would make the genome internally
/// inconsistent, so those genes are deleted outright rather than left
/// dangling or merely disabled. A genome with no neurons is returned
/// unchanged (safe no-op, not a panic).
pub fn remove_neuron(genome: &BrainGenome, rng: &mut Xorshift64Rng) -> BrainGenome {
    if genome.neuron_genes.is_empty() {
        return genome.clone();
    }
    let index = rng.next_index(genome.neuron_genes.len());
    let removed_id = genome.neuron_genes[index].id;

    let mut mutated = genome.clone();
    mutated.neuron_genes.remove(index);
    mutated
        .connection_genes
        .retain(|c| c.from_neuron != removed_id && c.to_neuron != removed_id);
    mutated
}

/// Adds one connection gene between two neurons chosen (with
/// replacement — self-loops are permitted) from the genome's existing
/// neuron genes, enabled, with a random weight within
/// `config.connection_weight_range`. A genome with no neurons is
/// returned unchanged, since there is nothing to connect.
pub fn add_connection(
    genome: &BrainGenome,
    rng: &mut Xorshift64Rng,
    config: &MutationConfig,
) -> BrainGenome {
    if genome.neuron_genes.is_empty() {
        return genome.clone();
    }
    let from = genome.neuron_genes[rng.next_index(genome.neuron_genes.len())].id;
    let to = genome.neuron_genes[rng.next_index(genome.neuron_genes.len())].id;
    let mut mutated = genome.clone();
    mutated.connection_genes.push(ConnectionGene {
        from_neuron: from,
        to_neuron: to,
        weight: next_in_range(
            rng,
            config.connection_weight_range.0,
            config.connection_weight_range.1,
        ),
        enabled: true,
    });
    mutated
}

/// Disables one randomly-chosen *enabled* connection gene. Per
/// `ConnectionGene`'s own documented NEAT-style design, "removal" here
/// means flipping `enabled = false`, not deleting the gene — a later
/// mutation can re-enable it rather than the lineage losing the gene
/// permanently. A genome with no enabled connections is returned
/// unchanged.
pub fn remove_connection(genome: &BrainGenome, rng: &mut Xorshift64Rng) -> BrainGenome {
    let enabled_indices: Vec<usize> = genome
        .connection_genes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.enabled)
        .map(|(i, _)| i)
        .collect();
    if enabled_indices.is_empty() {
        return genome.clone();
    }
    let chosen = enabled_indices[rng.next_index(enabled_indices.len())];
    let mut mutated = genome.clone();
    mutated.connection_genes[chosen].enabled = false;
    mutated
}

/// Perturbs every scalar hyperparameter gene by a random amount within
/// `config`'s magnitude, clamping each into `bounds` so the result is
/// always a valid genome — never a value a later `BrainGenome::new`
/// call would reject.
pub fn mutate_hyperparameters(
    genome: &BrainGenome,
    rng: &mut Xorshift64Rng,
    bounds: &BrainGenomeBounds,
    config: &MutationConfig,
) -> BrainGenome {
    let m = config.hyperparameter_perturbation_magnitude;
    let mut mutated = genome.clone();

    mutated.learning_rate = perturb(rng, mutated.learning_rate, m, bounds.learning_rate);
    mutated.discount_factor = perturb(rng, mutated.discount_factor, m, bounds.discount_factor);
    mutated.exploration_rate = perturb(rng, mutated.exploration_rate, m, bounds.exploration_rate);
    mutated.plasticity = perturb(rng, mutated.plasticity, m, bounds.plasticity);

    let capacity_delta =
        (mutated.memory_capacity as f32 * config.memory_capacity_perturbation_fraction) as i64;
    let delta = if capacity_delta == 0 {
        0
    } else {
        rng.next_index((2 * capacity_delta.unsigned_abs() + 1) as usize) as i64 - capacity_delta
    };
    let perturbed = mutated.memory_capacity as i64 + delta;
    mutated.memory_capacity = perturbed
        .max(bounds.min_memory_capacity as i64)
        .min(bounds.max_memory_capacity as i64) as u32;

    mutated
}

#[cfg(test)]
mod tests {
    use super::*;
    use brain_api::BrainArchitecture;

    fn base_genome() -> BrainGenome {
        BrainGenome::new(
            BrainGenome {
                architecture: BrainArchitecture::Tabular,
                learning_rate: 0.5,
                discount_factor: 0.5,
                exploration_rate: 0.5,
                memory_capacity: 1000,
                plasticity: 0.5,
                neuron_genes: vec![
                    NeuronGene { id: 0, bias: 0.1 },
                    NeuronGene { id: 1, bias: -0.1 },
                ],
                connection_genes: vec![ConnectionGene {
                    from_neuron: 0,
                    to_neuron: 1,
                    weight: 0.3,
                    enabled: true,
                }],
            },
            &BrainGenomeBounds::default(),
        )
        .expect("base genome should be valid")
    }

    #[test]
    fn add_neuron_assigns_a_fresh_id_one_past_the_current_maximum() {
        let genome = base_genome();
        let mut rng = Xorshift64Rng::new(1);
        let mutated = add_neuron(&genome, &mut rng, &MutationConfig::default());
        assert_eq!(mutated.neuron_genes.len(), 3);
        assert_eq!(mutated.neuron_genes.last().unwrap().id, 2);
    }

    #[test]
    fn add_neuron_on_an_empty_genome_starts_at_id_zero() {
        let mut genome = base_genome();
        genome.neuron_genes.clear();
        genome.connection_genes.clear();
        let mut rng = Xorshift64Rng::new(1);
        let mutated = add_neuron(&genome, &mut rng, &MutationConfig::default());
        assert_eq!(mutated.neuron_genes[0].id, 0);
    }

    #[test]
    fn remove_neuron_also_removes_every_connection_referencing_it() {
        let genome = base_genome();
        let mut rng = Xorshift64Rng::new(0); // picks index 0 -> neuron id 0
        let mutated = remove_neuron(&genome, &mut rng);
        assert_eq!(mutated.neuron_genes.len(), 1);
        assert!(
            mutated.connection_genes.is_empty(),
            "connection referencing the removed neuron must not dangle"
        );
    }

    #[test]
    fn remove_neuron_on_an_empty_genome_is_a_safe_no_op() {
        let mut genome = base_genome();
        genome.neuron_genes.clear();
        genome.connection_genes.clear();
        let mut rng = Xorshift64Rng::new(5);
        let mutated = remove_neuron(&genome, &mut rng);
        assert_eq!(mutated, genome);
    }

    #[test]
    fn add_connection_on_an_empty_genome_is_a_safe_no_op() {
        let mut genome = base_genome();
        genome.neuron_genes.clear();
        genome.connection_genes.clear();
        let mut rng = Xorshift64Rng::new(3);
        let mutated = add_connection(&genome, &mut rng, &MutationConfig::default());
        assert!(mutated.connection_genes.is_empty());
    }

    #[test]
    fn add_connection_references_only_existing_neuron_ids() {
        let genome = base_genome();
        let mut rng = Xorshift64Rng::new(9);
        let mutated = add_connection(&genome, &mut rng, &MutationConfig::default());
        let new_conn = mutated.connection_genes.last().unwrap();
        let valid_ids: Vec<u32> = genome.neuron_genes.iter().map(|n| n.id).collect();
        assert!(valid_ids.contains(&new_conn.from_neuron));
        assert!(valid_ids.contains(&new_conn.to_neuron));
        assert!(new_conn.enabled);
    }

    #[test]
    fn remove_connection_disables_rather_than_deletes_the_gene() {
        let genome = base_genome();
        let mut rng = Xorshift64Rng::new(2);
        let mutated = remove_connection(&genome, &mut rng);
        assert_eq!(
            mutated.connection_genes.len(),
            genome.connection_genes.len()
        );
        assert!(!mutated.connection_genes[0].enabled);
    }

    #[test]
    fn remove_connection_with_no_enabled_connections_is_a_safe_no_op() {
        let mut genome = base_genome();
        genome.connection_genes[0].enabled = false;
        let mut rng = Xorshift64Rng::new(4);
        let mutated = remove_connection(&genome, &mut rng);
        assert_eq!(mutated, genome);
    }

    #[test]
    fn mutate_hyperparameters_never_produces_a_genome_that_fails_validation() {
        let genome = base_genome();
        let bounds = BrainGenomeBounds::default();
        let config = MutationConfig::default();
        for seed in 0..200u64 {
            let mut rng = Xorshift64Rng::new(seed);
            let mutated = mutate_hyperparameters(&genome, &mut rng, &bounds, &config);
            assert!(
                BrainGenome::new(mutated, &bounds).is_ok(),
                "seed {seed} produced an out-of-bounds genome"
            );
        }
    }

    #[test]
    fn hyperparameter_perturbation_stays_within_the_configured_magnitude() {
        let genome = base_genome();
        let bounds = BrainGenomeBounds::default();
        let config = MutationConfig {
            hyperparameter_perturbation_magnitude: 0.05,
            ..MutationConfig::default()
        };
        let mut rng = Xorshift64Rng::new(11);
        let mutated = mutate_hyperparameters(&genome, &mut rng, &bounds, &config);
        assert!((mutated.learning_rate - genome.learning_rate).abs() <= 0.05 + f32::EPSILON);
    }

    #[test]
    fn same_seed_produces_identical_mutations_deterministically() {
        let genome = base_genome();
        let config = MutationConfig::default();
        let mut rng_a = Xorshift64Rng::new(77);
        let mut rng_b = Xorshift64Rng::new(77);
        let a = add_neuron(&genome, &mut rng_a, &config);
        let b = add_neuron(&genome, &mut rng_b, &config);
        assert_eq!(a, b);
    }
}
