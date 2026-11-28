//! Individual recognition via repeated-encounter tracking
//! (SPEC-communication-social.md §27, Success Criterion 3: "individual
//! recognition persists across repeated encounters"). Bounded, same
//! discipline as `memory::AssociativeMemory` — a real population cannot
//! let every individual remember every other individual it has ever
//! seen; capacity is finite and eviction is deterministic.
//!
//! This is deliberately *not* "trust" or "friendship" — just "have I
//! seen this individual before, and how often/recently." Whatever
//! higher-level social behavior might be built on top of that (not in
//! this module) is free to interpret it; recognition itself carries no
//! judgment.

use identifiers::IndividualId;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RecognitionConfig {
    /// Maximum number of distinct individuals remembered at once.
    pub capacity: usize,
}

impl Default for RecognitionConfig {
    fn default() -> Self {
        Self { capacity: 32 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct Encounter {
    individual: IndividualId,
    encounter_count: u32,
    last_seen_tick: u64,
}

/// Bounded repeated-encounter memory for one individual, about the
/// other individuals it has perceived. New individuals are remembered
/// up to `capacity`; beyond that, the least-recently-seen one is
/// evicted to make room — deterministically (never a random or
/// unspecified choice), so the same sequence of encounters always
/// produces the same surviving set.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RecognitionMemory {
    config: RecognitionConfig,
    encounters: Vec<Encounter>,
}

impl RecognitionMemory {
    pub fn new(config: RecognitionConfig) -> Self {
        assert!(config.capacity > 0, "recognition capacity must be positive");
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

    /// Record that `individual` was encountered at `tick`. Reinforces
    /// (increments the count, bumps last-seen) if already known;
    /// otherwise remembers it as new, evicting the least-recently-seen
    /// entry first if at capacity.
    ///
    /// **Known scope simplification, found during the C4 semantic-
    /// shortcut review, not yet fixed:** this takes the other
    /// individual's real `IndividualId` directly, which assumes the
    /// caller already knows who they're looking at — there is
    /// currently no perceivable, physically-grounded appearance
    /// signature in `senses`/`biology` that a caller could instead
    /// match against (the kind of "shape/colour signature" named in
    /// SPEC-survival-learning.md §19's sensory design). Recognition by
    /// omniscient ID rather than by appearance is a real simplification
    /// relative to "no omniscient inhabitants," not something this
    /// module can fix on its own — it would need a visual-appearance
    /// concept added to `biology`/`senses` first. Flagged here rather
    /// than silently assumed; tracked in
    /// `tasks/todo-communication-social.md`.
    pub fn record_encounter(&mut self, individual: IndividualId, tick: u64) {
        if let Some(entry) = self
            .encounters
            .iter_mut()
            .find(|e| e.individual == individual)
        {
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
            individual,
            encounter_count: 1,
            last_seen_tick: tick,
        });
    }

    /// How many times `individual` has been encountered, or `None` if
    /// it isn't currently remembered (never encountered, or evicted).
    pub fn encounter_count(&self, individual: IndividualId) -> Option<u32> {
        self.encounters
            .iter()
            .find(|e| e.individual == individual)
            .map(|e| e.encounter_count)
    }

    pub fn recognizes(&self, individual: IndividualId) -> bool {
        self.encounter_count(individual).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    #[test]
    fn an_individual_is_not_recognized_before_any_encounter() {
        let memory = RecognitionMemory::new(RecognitionConfig::default());
        assert!(!memory.recognizes(id(1)));
        assert_eq!(memory.encounter_count(id(1)), None);
    }

    #[test]
    fn repeated_encounters_accumulate_a_count_recognition_persists() {
        let mut memory = RecognitionMemory::new(RecognitionConfig::default());
        memory.record_encounter(id(1), 10);
        memory.record_encounter(id(1), 20);
        memory.record_encounter(id(1), 30);
        assert!(memory.recognizes(id(1)));
        assert_eq!(memory.encounter_count(id(1)), Some(3));
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_novel_encounters() {
        let config = RecognitionConfig { capacity: 4 };
        let mut memory = RecognitionMemory::new(config);
        for n in 0..100 {
            memory.record_encounter(id(n), n);
            assert!(
                memory.len() <= config.capacity,
                "recognition memory exceeded its configured capacity at individual {n}"
            );
        }
        assert_eq!(memory.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_least_recently_seen_goes_first() {
        let config = RecognitionConfig { capacity: 2 };
        let mut memory = RecognitionMemory::new(config);
        memory.record_encounter(id(1), 10); // oldest
        memory.record_encounter(id(2), 20);
        // At capacity. A third, brand-new individual forces an eviction;
        // id(1) is the least-recently-seen and must be the one dropped.
        memory.record_encounter(id(3), 30);
        assert!(
            !memory.recognizes(id(1)),
            "oldest entry should have been evicted"
        );
        assert!(memory.recognizes(id(2)));
        assert!(memory.recognizes(id(3)));
    }

    #[test]
    fn re_encountering_a_known_individual_refreshes_its_recency_protecting_it_from_eviction() {
        let config = RecognitionConfig { capacity: 2 };
        let mut memory = RecognitionMemory::new(config);
        memory.record_encounter(id(1), 10);
        memory.record_encounter(id(2), 20);
        // Refresh id(1) so it's now the most recent, not the oldest.
        memory.record_encounter(id(1), 30);
        // A new individual should now evict id(2), not id(1).
        memory.record_encounter(id(3), 40);
        assert!(
            memory.recognizes(id(1)),
            "refreshed entry should survive eviction"
        );
        assert!(
            !memory.recognizes(id(2)),
            "stale entry should have been evicted instead"
        );
    }
}
