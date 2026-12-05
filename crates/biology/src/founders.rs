//! Founder generation: the `FIXED` founding population mode
//! (SPEC-survival-learning.md §3.3/§3.4) — a configured number of
//! founders per inhabited region, randomized traits, zero acquired
//! knowledge.
//!
//! "Zero acquired knowledge" isn't an assertion to trust — [`Founder`]
//! simply has no field capable of holding language, geography, or
//! survival knowledge. There is nowhere for it to be.

use crate::traits::LifespanRange;
use crate::{BiologicalState, Sex, Traits};
use identifiers::{IndividualId, RegionId};

/// A founding individual: an identity, inherited traits, and a freshly
/// initialized biological state. Nothing else — no memory, no brain, no
/// inventory. Those arrive in later tasks, deliberately starting empty.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Founder {
    pub id: IndividualId,
    pub region: RegionId,
    pub traits: Traits,
    pub biology: BiologicalState,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn unit_f32(bits: u64) -> f32 {
    (bits >> 40) as f32 / (1u64 << 24) as f32
}

/// Generate `count` founders for `region`, deterministic given `seed`,
/// using the default lifespan range. Equivalent to
/// `generate_founders_with(seed, region, count, &LifespanRange::default())`.
pub fn generate_founders(seed: u64, region: RegionId, count: u32) -> Vec<Founder> {
    generate_founders_with(seed, region, count, &LifespanRange::default())
}

/// Generate `count` founders for `region`, deterministic given `seed`,
/// using an explicit lifespan range and the default founding-age range
/// (see [`generate_founders_with_ages`] for the fully explicit version).
/// This is the `FIXED` founding population mode: every inhabited region
/// gets exactly `count` founders, no more, no fewer, and no ecological
/// carrying-capacity adjustment is applied here (per spec §3.3, founding
/// size is independent of carrying capacity by default).
///
/// IDs are derived from `(region, index)`, assuming fewer than one
/// million founders per region — comfortably true for any configuration
/// this project uses.
pub fn generate_founders_with(
    seed: u64,
    region: RegionId,
    count: u32,
    lifespan_range: &LifespanRange,
) -> Vec<Founder> {
    generate_founders_with_ages(
        seed,
        region,
        count,
        lifespan_range,
        &FoundingAgeRange::default(),
    )
}

/// Minimum/maximum age, in simulation ticks, a founder may start at —
/// a founding population is colonizing adults, not newborns. Exists
/// specifically so a human-scale lifespan/maturity model doesn't create
/// a real dead zone: if every founder started at age zero, nobody could
/// conceive until `reproduction::FertilityConfig::
/// min_reproductive_age_ticks` had elapsed in-simulation, even though a
/// real founding population would already be adults. Default: 18-45
/// years, comfortably below `LifespanRange::default()`'s 60-90-year
/// minimum, so no founder can ever be generated already past its own
/// assigned lifespan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundingAgeRange {
    pub min_ticks: f32,
    pub max_ticks: f32,
}

impl Default for FoundingAgeRange {
    fn default() -> Self {
        Self {
            min_ticks: 18.0 * 52_596.0,
            max_ticks: 45.0 * 52_596.0,
        }
    }
}

/// Same as [`generate_founders_with`], but with the founding-age range
/// also explicit rather than always [`FoundingAgeRange::default`].
pub fn generate_founders_with_ages(
    seed: u64,
    region: RegionId,
    count: u32,
    lifespan_range: &LifespanRange,
    founding_age_range: &FoundingAgeRange,
) -> Vec<Founder> {
    let mut state = seed ^ region.value().wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let mut founders = Vec::with_capacity(count as usize);
    for index in 0..count {
        state = state.wrapping_add(index as u64);
        let lifespan_span = lifespan_range.max_ticks - lifespan_range.min_ticks;
        let traits = Traits::with_lifespan_range(
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            unit_f32(splitmix64(&mut state)),
            lifespan_range.min_ticks + unit_f32(splitmix64(&mut state)) * lifespan_span,
            unit_f32(splitmix64(&mut state)),
            lifespan_range,
        );
        let sex = if unit_f32(splitmix64(&mut state)) < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        };
        let founding_age_span = founding_age_range.max_ticks - founding_age_range.min_ticks;
        let age_ticks =
            founding_age_range.min_ticks + unit_f32(splitmix64(&mut state)) * founding_age_span;

        founders.push(Founder {
            id: IndividualId::new(region.value() * 1_000_000 + index as u64),
            region,
            traits,
            biology: BiologicalState::founder_with_age(sex, age_ticks),
        });
    }
    founders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_founders_with_default_range_matches_the_plain_generate_founders_function() {
        let a = generate_founders(42, RegionId::new(0), 20);
        let b = generate_founders_with(42, RegionId::new(0), 20, &LifespanRange::default());
        assert_eq!(
            a, b,
            "the config-struct refactor must not change default behavior"
        );
    }

    #[test]
    fn a_custom_lifespan_range_actually_changes_generated_founders_lifespans() {
        let narrow = LifespanRange {
            min_ticks: 1_000.0,
            max_ticks: 1_000.0,
        };
        let founders = generate_founders_with(42, RegionId::new(0), 20, &narrow);
        assert!(
            founders.iter().all(|f| f.traits.lifespan_ticks == 1_000.0),
            "a zero-width custom range must pin every founder's lifespan exactly, proving \
             this is a real, live knob"
        );
    }

    #[test]
    fn fixed_mode_produces_exactly_the_configured_count_all_in_the_requested_region() {
        let founders = generate_founders(1, RegionId::new(2), 20);
        assert_eq!(founders.len(), 20);
        assert!(founders.iter().all(|f| f.region == RegionId::new(2)));
    }

    #[test]
    fn every_founder_in_a_region_has_a_unique_id() {
        let founders = generate_founders(1, RegionId::new(0), 20);
        let mut ids: Vec<_> = founders.iter().map(|f| f.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 20, "all 20 founders must have distinct ids");
    }

    #[test]
    fn the_same_seed_produces_identical_founders() {
        let a = generate_founders(42, RegionId::new(0), 20);
        let b = generate_founders(42, RegionId::new(0), 20);
        assert_eq!(a, b);
    }

    #[test]
    fn different_seeds_produce_different_traits() {
        let a = generate_founders(42, RegionId::new(0), 20);
        let b = generate_founders(43, RegionId::new(0), 20);
        assert_ne!(a, b, "changing the seed must change the generated founders");
    }

    #[test]
    fn founders_start_with_the_exact_zero_knowledge_biological_baseline() {
        // There is no memory/knowledge field on Founder at all, but this
        // also checks the biology itself hasn't picked up any hidden
        // "head start" (partial hunger, prior injury) during generation
        // — every founder must match BiologicalState::founder_with_age
        // exactly for its own assigned age, modulo sex. Age itself is
        // deliberately *not* zero (see founders_start_at_a_realistic_
        // founding_adult_age below) — a founding population is
        // colonizing adults, not newborns.
        for founder in generate_founders(7, RegionId::new(0), 20) {
            let expected = BiologicalState::founder_with_age(
                founder.biology.sex(),
                founder.biology.age_ticks(),
            );
            assert_eq!(founder.biology, expected);
        }
    }

    #[test]
    fn founders_start_at_a_realistic_founding_adult_age() {
        let range = FoundingAgeRange::default();
        for founder in generate_founders(7, RegionId::new(0), 20) {
            let age = founder.biology.age_ticks();
            assert!(
                age >= range.min_ticks && age <= range.max_ticks,
                "founder age {age} outside the configured founding-age range \
                 {:?}..={:?}",
                range.min_ticks,
                range.max_ticks
            );
        }
    }

    #[test]
    fn a_custom_founding_age_range_actually_changes_generated_founders_ages() {
        let narrow = FoundingAgeRange {
            min_ticks: 500.0,
            max_ticks: 500.0,
        };
        let founders = generate_founders_with_ages(
            42,
            RegionId::new(0),
            20,
            &LifespanRange::default(),
            &narrow,
        );
        assert!(
            founders.iter().all(|f| f.biology.age_ticks() == 500.0),
            "a zero-width custom founding-age range must pin every founder's age exactly, \
             proving this is a real, live knob"
        );
    }

    #[test]
    fn founders_in_different_regions_do_not_collide_on_id() {
        let region_a = generate_founders(1, RegionId::new(0), 20);
        let region_b = generate_founders(1, RegionId::new(1), 20);
        for a in &region_a {
            assert!(region_b.iter().all(|b| b.id != a.id));
        }
    }
}
