//! Associative memory: learned associations between a compact sensory
//! signature and an outcome (SPEC-survival-learning.md §23.2 — "a
//! particular appearance followed by reduced hunger").

/// A compact appearance/sound/texture signature — deliberately *not*
/// the full 64-value `senses::Observation`. Associative memory stores a
/// summary worth remembering, not a raw frame; keeping this type
/// independent of `senses::ENCODING_VERSION` also means this crate has
/// no dependency on `senses` at all.
pub type SensorySignature = [f32; 8];

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AssociativeMemoryConfig {
    /// Maximum number of distinct associations held at once.
    pub capacity: usize,
    /// Strength lost per `decay()` call (one per tick, typically).
    pub decay_per_tick: f32,
    /// Strength gained each time an existing association is reinforced.
    pub reinforcement_amount: f32,
    /// Euclidean distance below which two signatures are treated as
    /// "the same" association rather than two different ones.
    pub match_threshold: f32,
}

impl Default for AssociativeMemoryConfig {
    fn default() -> Self {
        Self {
            capacity: 64,
            decay_per_tick: 0.001,
            reinforcement_amount: 0.1,
            match_threshold: 0.05,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct Association {
    signature: SensorySignature,
    outcome: f32,
    strength: f32,
    last_used_tick: u64,
}

/// Bounded associative memory. New associations are learned up to
/// `capacity`; beyond that, the weakest existing association is
/// evicted to make room — deterministically (lowest `strength`, ties
/// broken by oldest `last_used_tick`, then lowest insertion index).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AssociativeMemory {
    config: AssociativeMemoryConfig,
    entries: Vec<Association>,
}

impl AssociativeMemory {
    pub fn new(config: AssociativeMemoryConfig) -> Self {
        assert!(
            config.capacity > 0,
            "associative memory capacity must be positive"
        );
        Self {
            config,
            entries: Vec::with_capacity(config.capacity),
        }
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn distance(a: &SensorySignature, b: &SensorySignature) -> f32 {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f32>()
            .sqrt()
    }

    fn find_matching_index(&self, signature: &SensorySignature) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| Self::distance(&e.signature, signature) <= self.config.match_threshold)
    }

    /// Records (or reinforces) that `signature` was followed by
    /// `outcome` at `tick`. A matching existing association has its
    /// outcome updated and strength increased; a novel signature is
    /// learned as a new association, evicting the weakest one first if
    /// at capacity.
    pub fn observe(&mut self, signature: SensorySignature, outcome: f32, tick: u64) {
        if let Some(idx) = self.find_matching_index(&signature) {
            let entry = &mut self.entries[idx];
            entry.outcome = outcome;
            entry.strength = (entry.strength + self.config.reinforcement_amount).min(1.0);
            entry.last_used_tick = tick;
            return;
        }
        if self.entries.len() >= self.config.capacity {
            self.evict_weakest();
        }
        self.entries.push(Association {
            signature,
            outcome,
            strength: self.config.reinforcement_amount,
            last_used_tick: tick,
        });
    }

    fn evict_weakest(&mut self) {
        let idx = self
            .entries
            .iter()
            .enumerate()
            .min_by(|(i1, e1), (i2, e2)| {
                e1.strength
                    .partial_cmp(&e2.strength)
                    .expect("strength is never NaN")
                    .then(e1.last_used_tick.cmp(&e2.last_used_tick))
                    .then(i1.cmp(i2))
            })
            .map(|(idx, _)| idx)
            .expect("entries is non-empty when evicting");
        self.entries.remove(idx);
    }

    /// Applies one tick of decay to every held association's strength.
    /// Entries don't disappear from decay alone — only eviction removes
    /// them — but a fully decayed entry is always the first evicted.
    pub fn decay(&mut self) {
        for entry in &mut self.entries {
            entry.strength = (entry.strength - self.config.decay_per_tick).max(0.0);
        }
    }

    /// Returns the learned outcome for the closest-matching signature,
    /// if any association is within `match_threshold`.
    pub fn predict(&self, signature: &SensorySignature) -> Option<f32> {
        self.find_matching_index(signature)
            .map(|idx| self.entries[idx].outcome)
    }

    /// Returns the current reinforcement strength (0.0..=1.0) for the
    /// closest-matching signature, if any association is within
    /// `match_threshold`. Strength reflects how many times an
    /// association has been reinforced (and how recently, relative to
    /// decay) — it is *not* a measure of how consistent the associated
    /// outcome has been. Two signatures observed the same number of
    /// times have equal strength even if one was always followed by
    /// the same outcome and the other by a different one each time;
    /// [`predict`](Self::predict) only ever reflects the most recent
    /// observation, by design (see `docs/mechanics/memory.md`).
    pub fn strength_for(&self, signature: &SensorySignature) -> Option<f32> {
        self.find_matching_index(signature)
            .map(|idx| self.entries[idx].strength)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(value: f32) -> SensorySignature {
        [value; 8]
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_novel_signatures() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            capacity: 10,
            match_threshold: 0.0001,
            ..Default::default()
        });
        for i in 0..500 {
            mem.observe(signature(i as f32), 1.0, i as u64);
            assert!(mem.len() <= 10);
        }
        assert_eq!(mem.len(), 10);
    }

    #[test]
    fn a_matching_signature_is_reinforced_not_duplicated() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.5, 0);
        mem.observe(signature(1.0), 0.9, 1); // same signature, updated outcome
        assert_eq!(mem.len(), 1);
        assert_eq!(mem.predict(&signature(1.0)), Some(0.9));
    }

    #[test]
    fn strength_for_increases_with_reinforcement_regardless_of_outcome_consistency() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.5, 0);
        let after_one = mem.strength_for(&signature(1.0)).unwrap();
        // Reinforced three more times with a DIFFERENT outcome each
        // time — strength still climbs; it tracks exposure count, not
        // whether the outcome was consistent.
        mem.observe(signature(1.0), -0.9, 1);
        mem.observe(signature(1.0), 3.3, 2);
        mem.observe(signature(1.0), 0.0, 3);
        let after_four = mem.strength_for(&signature(1.0)).unwrap();
        assert!(
            after_four > after_one,
            "strength should climb with repeated exposure: {after_one} -> {after_four}"
        );
        // predict() only ever reflects the most recent outcome.
        assert_eq!(mem.predict(&signature(1.0)), Some(0.0));
    }

    #[test]
    fn strength_for_is_none_for_a_signature_never_observed() {
        let mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        assert_eq!(mem.strength_for(&signature(1.0)), None);
    }

    #[test]
    fn eviction_on_overflow_removes_the_weakest_association_deterministically() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            capacity: 2,
            match_threshold: 0.0001,
            reinforcement_amount: 0.1,
            ..Default::default()
        });
        mem.observe(signature(1.0), 10.0, 0);
        mem.observe(signature(2.0), 20.0, 1);
        // Reinforce signature 2.0 so it's strictly stronger than 1.0.
        mem.observe(signature(2.0), 20.0, 2);
        // A third, novel signature forces an eviction — the weaker
        // (signature 1.0, never reinforced) one must go, not 2.0.
        mem.observe(signature(3.0), 30.0, 3);
        assert_eq!(mem.len(), 2);
        assert_eq!(
            mem.predict(&signature(1.0)),
            None,
            "weakest entry should have been evicted"
        );
        assert_eq!(mem.predict(&signature(2.0)), Some(20.0));
        assert_eq!(mem.predict(&signature(3.0)), Some(30.0));
    }

    #[test]
    fn decay_reduces_strength_making_a_long_unused_entry_evict_first() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            capacity: 2,
            match_threshold: 0.0001,
            decay_per_tick: 0.05,
            reinforcement_amount: 0.1,
        });
        mem.observe(signature(1.0), 10.0, 0);
        // Decay signature 1.0 for a long time without ever reinforcing it.
        for _ in 0..10 {
            mem.decay();
        }
        mem.observe(signature(2.0), 20.0, 1);
        mem.observe(signature(3.0), 30.0, 2); // forces an eviction
        assert_eq!(
            mem.predict(&signature(1.0)),
            None,
            "fully decayed entry should evict first"
        );
    }

    #[test]
    fn a_signature_within_the_match_threshold_is_treated_as_the_same_association() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            match_threshold: 0.1,
            ..Default::default()
        });
        mem.observe([1.0; 8], 5.0, 0);
        let nearly_identical = [1.01; 8];
        assert_eq!(mem.predict(&nearly_identical), Some(5.0));
    }

    #[test]
    fn predicting_an_unlearned_signature_returns_none() {
        let mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        assert_eq!(mem.predict(&signature(99.0)), None);
    }

    #[test]
    fn a_populated_memory_round_trips_through_serialization_with_predictions_intact() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.5, 0);
        mem.observe(signature(2.0), 0.9, 1);
        let bytes = postcard::to_allocvec(&mem).unwrap();
        let decoded: AssociativeMemory = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded.predict(&signature(1.0)), Some(0.5));
        assert_eq!(decoded.predict(&signature(2.0)), Some(0.9));
    }
}
