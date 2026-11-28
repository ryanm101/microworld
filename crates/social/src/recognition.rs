//! Individual recognition via repeated-encounter tracking
//! (SPEC-communication-social.md §27, Success Criterion 3: "individual
//! recognition persists across repeated encounters"). Bounded, same
//! discipline as `memory::AssociativeMemory` — a real population cannot
//! let every individual remember every other individual it has ever
//! seen; capacity is finite and eviction is deterministic.
//!
//! **Appearance-based, not ID-based.** This used to take another
//! individual's real `IndividualId` directly — an internal
//! administrative identifier no sensory system could perceive, which
//! violated this project's "no omniscient inhabitants" boundary. It now
//! takes a [`biology::AppearanceSignature`] (the same kind of
//! perceivable, non-semantic signature `communication::VocalSignal`
//! already uses for sound), matched by similarity rather than exact
//! equality — see [`RecognitionConfig::similarity_threshold`]. Two
//! individuals with similar-enough appearances can genuinely be
//! mistaken for one another; that's intentional, not a defect.
//!
//! This is deliberately *not* "trust" or "friendship" — just "have I
//! seen this appearance before, and how often/recently." Whatever
//! higher-level social behavior might be built on top of that (not in
//! this module) is free to interpret it; recognition itself carries no
//! judgment.

use biology::AppearanceSignature;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RecognitionConfig {
    /// Maximum number of distinct appearances remembered at once.
    pub capacity: usize,
    /// Maximum Euclidean distance between two [`AppearanceSignature`]s
    /// for them to be treated as "the same individual, seen again."
    /// Larger values make recognition more forgiving of imperfect
    /// perception but also more prone to confusing two genuinely
    /// different individuals with similar appearances — that tradeoff
    /// is the point of this being a tunable threshold rather than
    /// exact-equality matching.
    pub similarity_threshold: f32,
}

impl Default for RecognitionConfig {
    fn default() -> Self {
        Self {
            capacity: 32,
            similarity_threshold: 0.15,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct Encounter {
    appearance: AppearanceSignature,
    encounter_count: u32,
    last_seen_tick: u64,
}

/// Bounded repeated-encounter memory for one individual, about the
/// appearances it has perceived. New appearances are remembered up to
/// `capacity`; beyond that, the least-recently-seen one is evicted to
/// make room — deterministically (never a random or unspecified
/// choice), so the same sequence of encounters always produces the
/// same surviving set.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RecognitionMemory {
    config: RecognitionConfig,
    encounters: Vec<Encounter>,
}

impl RecognitionMemory {
    pub fn new(config: RecognitionConfig) -> Self {
        assert!(config.capacity > 0, "recognition capacity must be positive");
        assert!(
            config.similarity_threshold >= 0.0,
            "similarity threshold cannot be negative"
        );
        Self {
            config,
            encounters: Vec::with_capacity(config.capacity),
        }
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.encounters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.encounters.is_empty()
    }

    /// Finds the stored entry closest to `appearance`, if any is
    /// within `similarity_threshold`. Ties (equal distance) resolve to
    /// the first match found, which is deterministic given insertion
    /// order is itself deterministic.
    fn closest_match_index(&self, appearance: &AppearanceSignature) -> Option<usize> {
        self.encounters
            .iter()
            .enumerate()
            .map(|(index, entry)| (index, entry.appearance.distance(appearance)))
            .filter(|(_, distance)| *distance <= self.config.similarity_threshold)
            .min_by(|(_, a), (_, b)| a.partial_cmp(b).expect("distance is never NaN"))
            .map(|(index, _)| index)
    }

    /// Record that an individual matching `appearance` was encountered
    /// at `tick`. Reinforces (increments the count, bumps last-seen) the
    /// closest existing entry if one is within
    /// `similarity_threshold`; otherwise remembers this appearance as
    /// new, evicting the least-recently-seen entry first if at
    /// capacity.
    pub fn record_encounter(&mut self, appearance: AppearanceSignature, tick: u64) {
        if let Some(index) = self.closest_match_index(&appearance) {
            let entry = &mut self.encounters[index];
            entry.encounter_count += 1;
            entry.last_seen_tick = tick;
            return;
        }

        if self.encounters.len() >= self.config.capacity {
            let evict_index = self
                .encounters
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_seen_tick)
                .map(|(index, _)| index)
                .expect("non-empty when at capacity");
            self.encounters.remove(evict_index);
        }

        self.encounters.push(Encounter {
            appearance,
            encounter_count: 1,
            last_seen_tick: tick,
        });
    }

    /// How many times an appearance matching `appearance` has been
    /// encountered, or `None` if nothing within `similarity_threshold`
    /// is currently remembered (never encountered, or evicted).
    pub fn encounter_count(&self, appearance: AppearanceSignature) -> Option<u32> {
        self.closest_match_index(&appearance)
            .map(|index| self.encounters[index].encounter_count)
    }

    pub fn recognizes(&self, appearance: AppearanceSignature) -> bool {
        self.encounter_count(appearance).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use biology::APPEARANCE_SIGNATURE_DIM;

    fn appearance(seed: f32) -> AppearanceSignature {
        AppearanceSignature([seed; APPEARANCE_SIGNATURE_DIM])
    }

    /// Nudges `base` by `delta` in every component — used to construct
    /// an appearance that's *similar but not identical* to another.
    fn nearby(base: AppearanceSignature, delta: f32) -> AppearanceSignature {
        AppearanceSignature(base.0.map(|v| v + delta))
    }

    #[test]
    fn an_appearance_is_not_recognized_before_any_encounter() {
        let memory = RecognitionMemory::new(RecognitionConfig::default());
        assert!(!memory.recognizes(appearance(0.1)));
        assert_eq!(memory.encounter_count(appearance(0.1)), None);
    }

    #[test]
    fn repeated_encounters_of_the_same_appearance_accumulate_a_count() {
        let mut memory = RecognitionMemory::new(RecognitionConfig::default());
        let who = appearance(0.3);
        memory.record_encounter(who, 10);
        memory.record_encounter(who, 20);
        memory.record_encounter(who, 30);
        assert!(memory.recognizes(who));
        assert_eq!(memory.encounter_count(who), Some(3));
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_novel_encounters() {
        let config = RecognitionConfig {
            capacity: 4,
            ..RecognitionConfig::default()
        };
        let mut memory = RecognitionMemory::new(config);
        // Spread seeds far enough apart (0.0, 1.0, 2.0, ...) that none
        // of these 100 appearances are ever within the default-scale
        // similarity threshold of each other — every one is genuinely
        // novel for this test's purpose.
        for n in 0..100 {
            memory.record_encounter(appearance(n as f32), n);
            assert!(
                memory.len() <= config.capacity,
                "recognition memory exceeded its configured capacity at encounter {n}"
            );
        }
        assert_eq!(memory.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_least_recently_seen_goes_first() {
        let config = RecognitionConfig {
            capacity: 2,
            ..RecognitionConfig::default()
        };
        let mut memory = RecognitionMemory::new(config);
        let first = appearance(0.0);
        let second = appearance(10.0);
        let third = appearance(20.0);
        memory.record_encounter(first, 10); // oldest
        memory.record_encounter(second, 20);
        // At capacity. A third, novel appearance forces an eviction;
        // `first` is the least-recently-seen and must be the one dropped.
        memory.record_encounter(third, 30);
        assert!(
            !memory.recognizes(first),
            "oldest entry should have been evicted"
        );
        assert!(memory.recognizes(second));
        assert!(memory.recognizes(third));
    }

    #[test]
    fn re_encountering_a_known_appearance_refreshes_its_recency_protecting_it_from_eviction() {
        let config = RecognitionConfig {
            capacity: 2,
            ..RecognitionConfig::default()
        };
        let mut memory = RecognitionMemory::new(config);
        let first = appearance(0.0);
        let second = appearance(10.0);
        let third = appearance(20.0);
        memory.record_encounter(first, 10);
        memory.record_encounter(second, 20);
        // Refresh `first` so it's now the most recent, not the oldest.
        memory.record_encounter(first, 30);
        // A new appearance should now evict `second`, not `first`.
        memory.record_encounter(third, 40);
        assert!(
            memory.recognizes(first),
            "refreshed entry should survive eviction"
        );
        assert!(
            !memory.recognizes(second),
            "stale entry should have been evicted instead"
        );
    }

    /// The core proof this fix is appearance-based and imperfect, not
    /// ID-based and perfect: two *distinct* individuals whose
    /// appearances happen to fall within `similarity_threshold` of each
    /// other are indistinguishable to this memory — recording an
    /// encounter with one reinforces the same entry as the other.
    #[test]
    fn two_similar_but_distinct_appearances_within_threshold_are_confused_for_one_another() {
        let config = RecognitionConfig {
            capacity: 8,
            similarity_threshold: 0.2,
        };
        let mut memory = RecognitionMemory::new(config);
        let individual_a = appearance(0.50);
        // Close enough to fall within the threshold (distance
        // sqrt(8 * 0.1^2) ≈ 0.283... wait — choose a delta that is
        // provably within threshold: 8 dims * delta^2 under sqrt must be
        // <= 0.2, so delta <= 0.2/sqrt(8) ≈ 0.0707.
        let individual_b = nearby(individual_a, 0.05);
        assert!(
            individual_a.distance(&individual_b) <= config.similarity_threshold,
            "test setup error: these two appearances must be within the configured threshold"
        );

        memory.record_encounter(individual_a, 10);
        // A genuinely different individual (B) is encountered next, but
        // their similar appearance is read back as "the same one again".
        memory.record_encounter(individual_b, 20);

        assert_eq!(
            memory.len(),
            1,
            "a similar-enough appearance must be merged into the existing entry, not stored as a second individual"
        );
        assert_eq!(
            memory.encounter_count(individual_a),
            Some(2),
            "both encounters should have reinforced the single, confused entry"
        );
    }

    /// The complementary negative case: appearances far enough apart
    /// are correctly treated as different individuals, not merged.
    #[test]
    fn appearances_beyond_the_threshold_are_recognized_as_distinct_individuals() {
        let config = RecognitionConfig {
            capacity: 8,
            similarity_threshold: 0.2,
        };
        let mut memory = RecognitionMemory::new(config);
        let individual_a = appearance(0.50);
        let individual_b = appearance(0.90); // distance ≈ 1.13, well beyond threshold

        memory.record_encounter(individual_a, 10);
        memory.record_encounter(individual_b, 20);

        assert_eq!(
            memory.len(),
            2,
            "sufficiently distinct appearances must be remembered as separate individuals"
        );
        assert_eq!(memory.encounter_count(individual_a), Some(1));
        assert_eq!(memory.encounter_count(individual_b), Some(1));
    }
}
