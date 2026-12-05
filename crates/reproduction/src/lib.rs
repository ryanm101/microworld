//! Fertility, gestation, birth, and genealogy (SPEC-survival-learning.md
//! §25). Reproduction consumes genomes (`genome` crate) and produces a
//! [`Newborn`] — never a brain, never memory. Those are deliberately
//! absent from this crate's API: `give_birth` has no parameter through
//! which a parent's *acquired* state (memory, learned brain weights)
//! could flow in, by construction, not by convention. Whatever memory
//! or brain a newborn eventually gets is attached afterward by the
//! caller, via fresh (therefore empty) construction — exactly like
//! founders already work in `biology::founders`.

use biology::{BiologicalState, LifespanRange, Sex, Traits};
use genome::{mutate, recombine, Genome, MutationConfig};
use identifiers::{IndividualId, RegionId};

/// Fertility/gestation tuning. The knob for "how easily does this
/// population reproduce" — construct a custom `FertilityConfig` per
/// experiment rather than editing the default.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FertilityConfig {
    /// Minimum `Traits::fertility` value, on *both* parents, required
    /// to conceive.
    pub min_fertility_trait: f32,
    /// How many ticks a pregnancy lasts before birth is possible.
    pub gestation_ticks: u64,
    /// Minimum age, in ticks, *both* parents must have reached before
    /// they can conceive — see `can_conceive`'s own doc comment for why
    /// this exists (a real human-timeline recalibration found no
    /// maturity gate existed at all: a newborn could conceive the tick
    /// after birth).
    pub min_reproductive_age_ticks: f32,
}

impl Default for FertilityConfig {
    /// Human-scale calibration, at this project's 1-tick≈10-minute /
    /// 144-ticks≈1-day convention (1 year ≈ 52,596 ticks): 9-month
    /// gestation (270 days, 9 thirty-day months — `38_880` ticks) and a
    /// 16-year reproductive maturity age (`841_536` ticks). Replaces the
    /// original 2,000-tick (≈14-day) gestation and no-maturity-gate-at-
    /// all placeholder, which made no sense once paired with
    /// `LifespanRange::default()`'s human-scale lifespan.
    fn default() -> Self {
        Self {
            min_fertility_trait: 0.3,
            gestation_ticks: 38_880,
            min_reproductive_age_ticks: 16.0 * 52_596.0,
        }
    }
}

/// Returned when conception or birth is attempted but a precondition
/// isn't met — callers should check `can_conceive`/gestation elapsed
/// before calling the mutating operations, but these errors exist so a
/// misuse is reported, not silently accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReproductionError {
    #[error("one or both parents are below the minimum fertility threshold")]
    BelowFertilityThreshold,
    #[error("one or both parents are below the minimum reproductive age")]
    TooYoungToConceive,
    #[error("the mother is already pregnant")]
    AlreadyPregnant,
    #[error("either parent is dead")]
    ParentIsDead,
    #[error("gestation is not yet complete: {elapsed_ticks} of {required_ticks} ticks")]
    GestationIncomplete {
        elapsed_ticks: u64,
        required_ticks: u64,
    },
}

/// Whether two parents are currently eligible to conceive. Checks
/// fertility trait thresholds, minimum reproductive age, that neither
/// parent is dead, and that the mother isn't already pregnant — it does
/// not mutate anything.
///
/// The age check is a real gap a human-timeline recalibration found: a
/// newborn (age zero) could conceive the very next tick, with nothing
/// anywhere enforcing a maturity period. `mother_age_ticks`/
/// `father_age_ticks` come from each parent's own
/// `biology::BiologicalState::age_ticks()`.
#[allow(clippy::too_many_arguments)]
pub fn can_conceive(
    mother_alive: bool,
    mother_pregnant: bool,
    mother_fertility_trait: f32,
    mother_age_ticks: f32,
    father_alive: bool,
    father_fertility_trait: f32,
    father_age_ticks: f32,
    config: &FertilityConfig,
) -> Result<(), ReproductionError> {
    if !mother_alive || !father_alive {
        return Err(ReproductionError::ParentIsDead);
    }
    if mother_pregnant {
        return Err(ReproductionError::AlreadyPregnant);
    }
    if mother_fertility_trait < config.min_fertility_trait
        || father_fertility_trait < config.min_fertility_trait
    {
        return Err(ReproductionError::BelowFertilityThreshold);
    }
    if mother_age_ticks < config.min_reproductive_age_ticks
        || father_age_ticks < config.min_reproductive_age_ticks
    {
        return Err(ReproductionError::TooYoungToConceive);
    }
    Ok(())
}

/// An in-progress pregnancy: who the parents are and when conception
/// happened, so elapsed gestation can be computed against the current
/// tick. Deliberately carries no biological or genomic payload — the
/// child's genome is computed once, at birth, not accumulated here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pregnancy {
    pub mother: IndividualId,
    pub father: IndividualId,
    pub conceived_tick: u64,
}

impl Pregnancy {
    pub fn elapsed_ticks(&self, current_tick: u64) -> u64 {
        current_tick.saturating_sub(self.conceived_tick)
    }

    pub fn is_ready_to_give_birth(&self, current_tick: u64, config: &FertilityConfig) -> bool {
        self.elapsed_ticks(current_tick) >= config.gestation_ticks
    }
}

/// Parentage and generational depth. Generation 0 is a founder; a
/// founder's child is generation 1, and so on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Genealogy {
    pub individual: IndividualId,
    pub parent_a: IndividualId,
    pub parent_b: IndividualId,
    pub generation: u32,
}

/// A newly-born individual: identity, inherited (recombined, mutated)
/// traits, a freshly-initialized biological state, and genealogy.
/// Nothing else — see the module doc for why memory/brain are
/// deliberately not here.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Newborn {
    pub id: IndividualId,
    pub region: RegionId,
    pub traits: Traits,
    pub biology: BiologicalState,
    pub genealogy: Genealogy,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Give birth, once gestation is complete. The child's genome is the
/// recombination (then mutation) of both parents' *current phenotype*
/// genomes (`Genome::from_traits`) — acquired traits changes during the
/// parents' lives (there are none in this phase; traits are fixed at
/// birth) would flow through, but learned brain/memory state never
/// would, since neither parent genome nor this function's signature has
/// anywhere to carry it.
#[allow(clippy::too_many_arguments)]
pub fn give_birth(
    pregnancy: &Pregnancy,
    current_tick: u64,
    mother_traits: &Traits,
    father_traits: &Traits,
    child_id: IndividualId,
    region: RegionId,
    generation: u32,
    mutation_config: &MutationConfig,
    lifespan_range: &LifespanRange,
    seed: u64,
    config: &FertilityConfig,
) -> Result<Newborn, ReproductionError> {
    if !pregnancy.is_ready_to_give_birth(current_tick, config) {
        return Err(ReproductionError::GestationIncomplete {
            elapsed_ticks: pregnancy.elapsed_ticks(current_tick),
            required_ticks: config.gestation_ticks,
        });
    }

    let mother_genome = Genome::from_traits(mother_traits);
    let father_genome = Genome::from_traits(father_traits);

    let mut state = seed;
    let recombination_seed = splitmix64(&mut state);
    let mutation_seed = splitmix64(&mut state);
    let sex_draw = splitmix64(&mut state);

    let child_genome = recombine(&mother_genome, &father_genome, recombination_seed);
    let mutated_genome = mutate(
        &child_genome,
        mutation_config,
        lifespan_range,
        mutation_seed,
    );
    let traits = mutated_genome.to_traits(lifespan_range);

    let sex = if (sex_draw >> 40).is_multiple_of(2) {
        Sex::Female
    } else {
        Sex::Male
    };

    Ok(Newborn {
        id: child_id,
        region,
        traits,
        biology: BiologicalState::founder(sex),
        genealogy: Genealogy {
            individual: child_id,
            parent_a: pregnancy.mother,
            parent_b: pregnancy.father,
            generation,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use biology::Sex;

    fn traits_with_fertility(fertility: f32) -> Traits {
        Traits::new(
            0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, fertility,
        )
    }

    fn ready_pregnancy() -> Pregnancy {
        Pregnancy {
            mother: IndividualId::new(1),
            father: IndividualId::new(2),
            conceived_tick: 0,
        }
    }

    /// A comfortably-above-`min_reproductive_age_ticks` age, used by
    /// every test below that isn't itself testing the age gate — keeps
    /// those tests about fertility/death/pregnancy, not age.
    const ADULT_AGE: f32 = 1_000_000.0;

    #[test]
    fn two_fertile_living_unpregnant_parents_can_conceive() {
        let config = FertilityConfig::default();
        assert_eq!(
            can_conceive(true, false, 0.5, ADULT_AGE, true, 0.5, ADULT_AGE, &config),
            Ok(())
        );
    }

    #[test]
    fn a_dead_parent_cannot_conceive() {
        let config = FertilityConfig::default();
        assert_eq!(
            can_conceive(false, false, 0.5, ADULT_AGE, true, 0.5, ADULT_AGE, &config),
            Err(ReproductionError::ParentIsDead)
        );
        assert_eq!(
            can_conceive(true, false, 0.5, ADULT_AGE, false, 0.5, ADULT_AGE, &config),
            Err(ReproductionError::ParentIsDead)
        );
    }

    #[test]
    fn an_already_pregnant_mother_cannot_conceive_again() {
        let config = FertilityConfig::default();
        assert_eq!(
            can_conceive(true, true, 0.5, ADULT_AGE, true, 0.5, ADULT_AGE, &config),
            Err(ReproductionError::AlreadyPregnant)
        );
    }

    #[test]
    fn below_threshold_fertility_on_either_parent_blocks_conception() {
        let config = FertilityConfig::default();
        assert_eq!(
            can_conceive(true, false, 0.0, ADULT_AGE, true, 0.5, ADULT_AGE, &config),
            Err(ReproductionError::BelowFertilityThreshold)
        );
        assert_eq!(
            can_conceive(true, false, 0.5, ADULT_AGE, true, 0.0, ADULT_AGE, &config),
            Err(ReproductionError::BelowFertilityThreshold)
        );
    }

    #[test]
    fn below_minimum_reproductive_age_on_either_parent_blocks_conception() {
        let config = FertilityConfig::default();
        let too_young = config.min_reproductive_age_ticks - 1.0;
        assert_eq!(
            can_conceive(true, false, 0.5, too_young, true, 0.5, ADULT_AGE, &config),
            Err(ReproductionError::TooYoungToConceive)
        );
        assert_eq!(
            can_conceive(true, false, 0.5, ADULT_AGE, true, 0.5, too_young, &config),
            Err(ReproductionError::TooYoungToConceive)
        );
    }

    #[test]
    fn exactly_the_minimum_reproductive_age_is_old_enough() {
        let config = FertilityConfig::default();
        assert_eq!(
            can_conceive(
                true,
                false,
                0.5,
                config.min_reproductive_age_ticks,
                true,
                0.5,
                config.min_reproductive_age_ticks,
                &config
            ),
            Ok(())
        );
    }

    #[test]
    fn gestation_elapsed_is_computed_correctly() {
        let pregnancy = ready_pregnancy();
        assert_eq!(pregnancy.elapsed_ticks(500), 500);
        assert_eq!(pregnancy.elapsed_ticks(0), 0);
    }

    #[test]
    fn birth_before_gestation_completes_is_rejected() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let result = give_birth(
            &pregnancy,
            config.gestation_ticks - 1,
            &traits_with_fertility(0.5),
            &traits_with_fertility(0.5),
            IndividualId::new(99),
            RegionId::new(1),
            1,
            &MutationConfig::default(),
            &LifespanRange::default(),
            42,
            &config,
        );
        assert_eq!(
            result,
            Err(ReproductionError::GestationIncomplete {
                elapsed_ticks: config.gestation_ticks - 1,
                required_ticks: config.gestation_ticks,
            })
        );
    }

    #[test]
    fn birth_after_gestation_completes_succeeds_and_links_genealogy_correctly() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let newborn = give_birth(
            &pregnancy,
            config.gestation_ticks,
            &traits_with_fertility(0.5),
            &traits_with_fertility(0.5),
            IndividualId::new(99),
            RegionId::new(1),
            1,
            &MutationConfig::default(),
            &LifespanRange::default(),
            42,
            &config,
        )
        .unwrap();

        assert_eq!(newborn.id, IndividualId::new(99));
        assert_eq!(newborn.genealogy.individual, IndividualId::new(99));
        assert_eq!(newborn.genealogy.parent_a, IndividualId::new(1));
        assert_eq!(newborn.genealogy.parent_b, IndividualId::new(2));
        assert_eq!(newborn.genealogy.generation, 1);
        assert!(newborn.biology.is_alive());
        assert_eq!(newborn.biology.age_ticks(), 0.0);
        assert_eq!(newborn.biology.health(), 1.0);
    }

    #[test]
    fn birth_is_deterministic_given_the_same_seed() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let make = || {
            give_birth(
                &pregnancy,
                config.gestation_ticks,
                &traits_with_fertility(0.5),
                &traits_with_fertility(0.9),
                IndividualId::new(5),
                RegionId::new(1),
                1,
                &MutationConfig::default(),
                &LifespanRange::default(),
                777,
                &config,
            )
            .unwrap()
        };
        assert_eq!(make(), make());
    }

    #[test]
    fn child_traits_are_within_valid_bounds_even_from_extreme_parents() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let extreme_a = Traits::new(1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 100_000.0, 1.0);
        let extreme_b = Traits::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 20_000.0, 0.0);
        for seed in 0..100 {
            let newborn = give_birth(
                &pregnancy,
                config.gestation_ticks,
                &extreme_a,
                &extreme_b,
                IndividualId::new(seed),
                RegionId::new(1),
                1,
                &MutationConfig::default(),
                &LifespanRange::default(),
                seed,
                &config,
            )
            .unwrap();
            assert!((0.0..=1.0).contains(&newborn.traits.strength));
            assert!((0.0..=1.0).contains(&newborn.traits.fertility));
            assert!(
                newborn.traits.lifespan_ticks >= LifespanRange::default().min_ticks
                    && newborn.traits.lifespan_ticks <= LifespanRange::default().max_ticks
            );
        }
    }

    #[test]
    fn genealogy_survives_a_serialization_round_trip() {
        let genealogy = Genealogy {
            individual: IndividualId::new(42),
            parent_a: IndividualId::new(1),
            parent_b: IndividualId::new(2),
            generation: 3,
        };
        let bytes = postcard::to_allocvec(&genealogy).unwrap();
        let decoded: Genealogy = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(genealogy, decoded);
    }

    #[test]
    fn a_newborn_struct_round_trips_through_serialization() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let newborn = give_birth(
            &pregnancy,
            config.gestation_ticks,
            &traits_with_fertility(0.5),
            &traits_with_fertility(0.5),
            IndividualId::new(7),
            RegionId::new(1),
            1,
            &MutationConfig::default(),
            &LifespanRange::default(),
            1,
            &config,
        )
        .unwrap();
        let bytes = postcard::to_allocvec(&newborn).unwrap();
        let decoded: Newborn = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(newborn, decoded);
    }

    /// Not an inference: `give_birth`'s full signature is visible right
    /// above in this same file. There is no parameter of any memory
    /// type, and `Newborn` has no memory field — so whatever memory a
    /// newborn ends up with cannot have come from a parent through this
    /// function; it can only be freshly constructed by the caller
    /// afterward. This test demonstrates what "freshly constructed"
    /// actually yields, using the real `memory` crate, not a mock.
    #[test]
    fn whatever_memory_a_caller_attaches_to_a_newborn_starts_genuinely_empty() {
        use memory::{
            AssociativeMemory, AssociativeMemoryConfig, SpatialMemory, SpatialMemoryConfig,
            WorkingMemory, WorkingMemoryConfig,
        };

        let associative = AssociativeMemory::new(AssociativeMemoryConfig::default());
        let spatial = SpatialMemory::new(SpatialMemoryConfig::default());
        let working: WorkingMemory<f32> = WorkingMemory::new(WorkingMemoryConfig::default());

        assert!(
            associative.is_empty(),
            "a freshly constructed associative memory must be empty"
        );
        assert!(
            spatial.is_empty(),
            "a freshly constructed spatial memory must be empty"
        );
        assert!(
            working.is_empty(),
            "a freshly constructed working memory must be empty"
        );
    }

    #[test]
    fn mixed_sex_offspring_occur_across_many_births_not_always_the_same_sex() {
        let pregnancy = ready_pregnancy();
        let config = FertilityConfig::default();
        let mut saw_female = false;
        let mut saw_male = false;
        for seed in 0..200 {
            let newborn = give_birth(
                &pregnancy,
                config.gestation_ticks,
                &traits_with_fertility(0.5),
                &traits_with_fertility(0.5),
                IndividualId::new(seed),
                RegionId::new(1),
                1,
                &MutationConfig::default(),
                &LifespanRange::default(),
                seed,
                &config,
            )
            .unwrap();
            match newborn.biology.sex() {
                Sex::Female => saw_female = true,
                Sex::Male => saw_male = true,
            }
            if saw_female && saw_male {
                break;
            }
        }
        assert!(
            saw_female && saw_male,
            "sex determination must not be constant"
        );
    }
}
