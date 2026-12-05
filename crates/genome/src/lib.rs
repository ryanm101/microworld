//! Heritable genome: sexual recombination and random mutation of trait
//! genes (SPEC-survival-learning.md §25).
//!
//! A [`Genome`] is isomorphic to [`biology::Traits`] — every founder
//! already has a `Traits` value (SPEC §18.2's inherited characteristics),
//! so any individual's existing phenotype can serve directly as a
//! genome source for recombination (`Genome::from_traits`). No retrofit
//! of founder generation is needed: founders already have the only
//! thing a genome needs to exist.
//!
//! Acquired state (memory, learned brain weights) is never part of a
//! genome and never flows through `recombine`/`mutate` — only the
//! heritable trait genes do, per SPEC §25's "newborn individuals begin
//! with empty acquired memories."

use biology::{LifespanRange, Traits};

/// Number of heritable genes in a [`Genome`] — one per `Traits` field.
/// Named so `genes()`/`from_genes()` and the recombination/mutation
/// loops don't each repeat the same bare `11`.
const GENE_COUNT: usize = 11;

/// Raw heritable gene values — unclamped, unlike `Traits`. Recombination
/// and mutation can overshoot `Traits`'s valid ranges before the final
/// `to_traits()` conversion clamps them back, exactly like founder
/// generation already does for randomly-generated traits.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Genome {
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

impl Genome {
    /// Read a parent's current phenotype as a genome. This is the only
    /// way a `Genome` normally comes into existence for an existing
    /// individual — there is no separate "genotype" storage distinct
    /// from `Traits` in this phase.
    pub fn from_traits(traits: &Traits) -> Self {
        Self {
            strength: traits.strength,
            endurance: traits.endurance,
            movement_speed: traits.movement_speed,
            sensory_acuity: traits.sensory_acuity,
            curiosity: traits.curiosity,
            aggression: traits.aggression,
            sociability: traits.sociability,
            risk_tolerance: traits.risk_tolerance,
            metabolic_efficiency: traits.metabolic_efficiency,
            lifespan_ticks: traits.lifespan_ticks,
            fertility: traits.fertility,
        }
    }

    /// Convert back to a clamped, valid phenotype, using the given
    /// lifespan range (matching `Traits::with_lifespan_range`'s
    /// per-experiment calibration knob).
    pub fn to_traits(&self, lifespan_range: &LifespanRange) -> Traits {
        Traits::with_lifespan_range(
            self.strength,
            self.endurance,
            self.movement_speed,
            self.sensory_acuity,
            self.curiosity,
            self.aggression,
            self.sociability,
            self.risk_tolerance,
            self.metabolic_efficiency,
            self.lifespan_ticks,
            self.fertility,
            lifespan_range,
        )
    }

    fn genes(&self) -> [f32; GENE_COUNT] {
        [
            self.strength,
            self.endurance,
            self.movement_speed,
            self.sensory_acuity,
            self.curiosity,
            self.aggression,
            self.sociability,
            self.risk_tolerance,
            self.metabolic_efficiency,
            self.lifespan_ticks,
            self.fertility,
        ]
    }

    fn from_genes(genes: [f32; GENE_COUNT]) -> Self {
        Self {
            strength: genes[0],
            endurance: genes[1],
            movement_speed: genes[2],
            sensory_acuity: genes[3],
            curiosity: genes[4],
            aggression: genes[5],
            sociability: genes[6],
            risk_tolerance: genes[7],
            metabolic_efficiency: genes[8],
            lifespan_ticks: genes[9],
            fertility: genes[10],
        }
    }
}

/// Mutation tuning. This is the knob for "how much do genes drift
/// across generations" — construct a custom `MutationConfig` per
/// experiment rather than editing the default.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MutationConfig {
    /// Probability, per gene, that a mutation is applied at all.
    pub mutation_rate: f32,
    /// Maximum absolute perturbation (`±max_perturbation`) applied to a
    /// gene that does mutate, uniformly distributed.
    pub max_perturbation: f32,
}

impl Default for MutationConfig {
    fn default() -> Self {
        Self {
            mutation_rate: 0.05,
            max_perturbation: 0.1,
        }
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform value in `0.0..=1.0` from the high bits of a splitmix64 draw.
fn unit_f32(bits: u64) -> f32 {
    (bits >> 40) as f32 / (1u64 << 24) as f32
}

/// Uniform value in `-1.0..=1.0`.
fn signed_unit_f32(bits: u64) -> f32 {
    unit_f32(bits) * 2.0 - 1.0
}

/// Sexual recombination: uniform crossover. Each gene is independently
/// taken from `a` or `b` with equal probability. Deterministic given
/// `seed` — same `(a, b, seed)` always produces the same child genome.
pub fn recombine(a: &Genome, b: &Genome, seed: u64) -> Genome {
    let mut state = seed;
    let a_genes = a.genes();
    let b_genes = b.genes();
    let mut child = [0.0f32; GENE_COUNT];
    for i in 0..GENE_COUNT {
        let draw = splitmix64(&mut state);
        child[i] = if unit_f32(draw) < 0.5 {
            a_genes[i]
        } else {
            b_genes[i]
        };
    }
    Genome::from_genes(child)
}

/// Index of the one gene (`lifespan_ticks`) stored as a raw absolute
/// tick count rather than normalized to `0.0..=1.0` like every other
/// gene — see [`mutate`]'s own doc comment for why this needs special
/// handling.
const LIFESPAN_GENE_INDEX: usize = 9;

/// Random mutation, applied independently per gene. Deterministic given
/// `seed`. A gene that mutates is perturbed by a uniform amount in
/// `±config.max_perturbation`; genes are otherwise left exactly as-is
/// (not merely "close to" unchanged).
///
/// `lifespan_ticks` is the one exception: every other gene lives in
/// `0.0..=1.0`, so a flat `±config.max_perturbation` (itself a
/// `0.0..=1.0`-scale value) is a meaningful perturbation for all of
/// them — but `lifespan_ticks` is a raw absolute tick count, currently
/// in the low millions under a human-scale `LifespanRange`. A found-
/// in-production bug: applying the same flat `±0.1`-ish perturbation to
/// a multi-million-tick value is smaller than an `f32`'s own precision
/// at that magnitude (the gap between representable `f32` values near
/// 3.1 million is 0.25, *larger* than a typical `max_perturbation` like
/// `0.1`-`0.2`) — the perturbation would round to either exactly zero
/// or overshoot its own stated bound, and either way carries no real
/// signal. This gene's perturbation is instead scaled by
/// `lifespan_range`'s own span, so `max_perturbation` means the same
/// *relative* thing for every gene regardless of its absolute scale.
pub fn mutate(
    genome: &Genome,
    config: &MutationConfig,
    lifespan_range: &LifespanRange,
    seed: u64,
) -> Genome {
    let mut state = seed;
    let genes = genome.genes();
    let lifespan_span = lifespan_range.max_ticks - lifespan_range.min_ticks;
    let mut mutated = [0.0f32; GENE_COUNT];
    for i in 0..GENE_COUNT {
        let decision_draw = splitmix64(&mut state);
        let perturbation_draw = splitmix64(&mut state);
        let scale = if i == LIFESPAN_GENE_INDEX {
            config.max_perturbation * lifespan_span
        } else {
            config.max_perturbation
        };
        mutated[i] = if unit_f32(decision_draw) < config.mutation_rate {
            genes[i] + signed_unit_f32(perturbation_draw) * scale
        } else {
            genes[i]
        };
    }
    Genome::from_genes(mutated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_traits(seed_value: f32) -> Traits {
        Traits::new(
            seed_value, seed_value, seed_value, seed_value, seed_value, seed_value, seed_value,
            seed_value, seed_value, 50_000.0, seed_value,
        )
    }

    #[test]
    fn from_traits_then_to_traits_round_trips_unchanged() {
        let traits = sample_traits(0.42);
        let genome = Genome::from_traits(&traits);
        let round_tripped = genome.to_traits(&LifespanRange::default());
        assert_eq!(traits, round_tripped);
    }

    #[test]
    fn recombination_is_deterministic_given_the_same_seed() {
        let a = Genome::from_traits(&sample_traits(0.1));
        let b = Genome::from_traits(&sample_traits(0.9));
        let child1 = recombine(&a, &b, 12345);
        let child2 = recombine(&a, &b, 12345);
        assert_eq!(child1, child2, "same inputs must produce the same child");
    }

    #[test]
    fn a_different_seed_can_produce_a_different_child() {
        let a = Genome::from_traits(&sample_traits(0.1));
        let b = Genome::from_traits(&sample_traits(0.9));
        let mut saw_a_difference = false;
        for seed in 0..50 {
            let c1 = recombine(&a, &b, seed);
            let c2 = recombine(&a, &b, seed + 1_000_000);
            if c1 != c2 {
                saw_a_difference = true;
                break;
            }
        }
        assert!(
            saw_a_difference,
            "different seeds must be able to produce different children, \
             otherwise recombination isn't actually using the seed"
        );
    }

    #[test]
    fn every_gene_in_the_child_comes_from_exactly_one_parent() {
        let a = Genome::from_traits(&sample_traits(0.1));
        let b = Genome::from_traits(&sample_traits(0.9));
        let child = recombine(&a, &b, 777);
        for (child_gene, (a_gene, b_gene)) in child
            .genes()
            .iter()
            .zip(a.genes().iter().zip(b.genes().iter()))
        {
            assert!(
                *child_gene == *a_gene || *child_gene == *b_gene,
                "child gene {child_gene} must exactly equal parent A's {a_gene} or parent B's {b_gene}"
            );
        }
    }

    #[test]
    fn recombining_two_identical_parents_always_matches_both() {
        let a = Genome::from_traits(&sample_traits(0.5));
        let b = a;
        for seed in 0..20 {
            let child = recombine(&a, &b, seed);
            assert_eq!(child, a);
        }
    }

    #[test]
    fn mutation_is_deterministic_given_the_same_seed() {
        let genome = Genome::from_traits(&sample_traits(0.5));
        let config = MutationConfig::default();
        let m1 = mutate(&genome, &config, &LifespanRange::default(), 42);
        let m2 = mutate(&genome, &config, &LifespanRange::default(), 42);
        assert_eq!(m1, m2);
    }

    #[test]
    fn zero_mutation_rate_never_changes_any_gene() {
        let genome = Genome::from_traits(&sample_traits(0.5));
        let config = MutationConfig {
            mutation_rate: 0.0,
            max_perturbation: 10.0, // deliberately huge — rate=0 must still block it
        };
        for seed in 0..50 {
            let mutated = mutate(&genome, &config, &LifespanRange::default(), seed);
            assert_eq!(
                mutated, genome,
                "a zero mutation rate must leave every gene untouched, \
                 regardless of how large max_perturbation is"
            );
        }
    }

    #[test]
    fn the_lifespan_genes_perturbation_scale_is_a_real_live_knob() {
        // A wide range must let the lifespan gene actually drift by a
        // large absolute amount (proving it's scaled, not silently
        // clamped to the same flat bound every other gene uses); a
        // zero-width range must pin it exactly, the same "real, live
        // knob" proof this crate's other range-sensitive tests already
        // use.
        let genome = Genome::from_traits(&sample_traits(0.5));
        let config = MutationConfig {
            mutation_rate: 1.0,
            max_perturbation: 0.2,
        };
        let wide = LifespanRange {
            min_ticks: 0.0,
            max_ticks: 10_000_000.0,
        };
        let any_large_drift = (0..50u64).any(|seed| {
            let mutated = mutate(&genome, &config, &wide, seed);
            (mutated.lifespan_ticks - genome.lifespan_ticks).abs() > 1.0
        });
        assert!(
            any_large_drift,
            "a wide lifespan range must let the lifespan gene drift by more than a flat \
             0.2 at least once across 50 seeds"
        );

        let zero_width = LifespanRange {
            min_ticks: 4_000_000.0,
            max_ticks: 4_000_000.0,
        };
        for seed in 0..20 {
            let mutated = mutate(&genome, &config, &zero_width, seed);
            assert_eq!(
                mutated.lifespan_ticks, genome.lifespan_ticks,
                "a zero-width lifespan range must pin the lifespan gene exactly, even when \
                 mutation_rate is 1.0"
            );
        }
    }

    #[test]
    fn a_mutated_gene_never_drifts_further_than_max_perturbation() {
        let genome = Genome::from_traits(&sample_traits(0.5));
        let config = MutationConfig {
            mutation_rate: 1.0, // force every gene to mutate, worst case
            max_perturbation: 0.2,
        };
        let lifespan_range = LifespanRange::default();
        // The lifespan gene's own bound is scaled by the range's span
        // (see `mutate`'s own doc comment for why) — every other gene
        // stays on the flat, `0.0..=1.0`-scale bound.
        let lifespan_bound = 0.2 * (lifespan_range.max_ticks - lifespan_range.min_ticks);
        for seed in 0..200 {
            let mutated = mutate(&genome, &config, &lifespan_range, seed);
            for (idx, (original, changed)) in genome
                .genes()
                .iter()
                .zip(mutated.genes().iter())
                .enumerate()
            {
                let bound = if idx == LIFESPAN_GENE_INDEX {
                    lifespan_bound
                } else {
                    0.2
                };
                assert!(
                    (changed - original).abs() <= bound + f32::EPSILON,
                    "gene {idx} drifted by {} which exceeds its max_perturbation bound {bound}",
                    (changed - original).abs()
                );
            }
        }
    }

    #[test]
    fn mutated_genomes_still_clamp_to_valid_trait_bounds_after_to_traits() {
        // Push every gene far outside 0.0..=1.0 via large mutation, then
        // confirm the phenotype conversion still clamps correctly —
        // mutation operates on raw genes and can overshoot; it's
        // to_traits()'s job (via Traits::with_lifespan_range) to clamp.
        let genome = Genome::from_traits(&sample_traits(0.5));
        let config = MutationConfig {
            mutation_rate: 1.0,
            max_perturbation: 50.0,
        };
        for seed in 0..100 {
            let mutated = mutate(&genome, &config, &LifespanRange::default(), seed);
            let traits = mutated.to_traits(&LifespanRange::default());
            assert!((0.0..=1.0).contains(&traits.strength));
            assert!((0.0..=1.0).contains(&traits.endurance));
            assert!((0.0..=1.0).contains(&traits.movement_speed));
            assert!((0.0..=1.0).contains(&traits.sensory_acuity));
            assert!((0.0..=1.0).contains(&traits.curiosity));
            assert!((0.0..=1.0).contains(&traits.aggression));
            assert!((0.0..=1.0).contains(&traits.sociability));
            assert!((0.0..=1.0).contains(&traits.risk_tolerance));
            assert!((0.0..=1.0).contains(&traits.metabolic_efficiency));
            assert!((0.0..=1.0).contains(&traits.fertility));
            assert!(
                traits.lifespan_ticks >= LifespanRange::default().min_ticks
                    && traits.lifespan_ticks <= LifespanRange::default().max_ticks
            );
        }
    }

    #[test]
    fn recombine_then_mutate_round_trips_through_serde() {
        let a = Genome::from_traits(&sample_traits(0.2));
        let b = Genome::from_traits(&sample_traits(0.8));
        let child = recombine(&a, &b, 9);
        let mutated = mutate(
            &child,
            &MutationConfig::default(),
            &LifespanRange::default(),
            99,
        );
        let bytes = postcard::to_allocvec(&mutated).unwrap();
        let decoded: Genome = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(mutated, decoded);
    }
}
