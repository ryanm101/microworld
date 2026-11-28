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
    /// Strength gained when an existing association is reinforced by a
    /// new observation whose outcome is consistent with the one
    /// already held (within `outcome_consistency_tolerance`); lost,
    /// symmetrically, when it isn't. See `observe`'s doc comment.
    pub reinforcement_amount: f32,
    /// Euclidean distance below which two signatures are treated as
    /// "the same" association rather than two different ones.
    pub match_threshold: f32,
    /// Maximum absolute difference between a newly observed outcome
    /// and an association's current outcome for the two to still count
    /// as "the same outcome" for reinforcement purposes. Two different
    /// real reward magnitudes from slightly different biological
    /// circumstances shouldn't register as a broken prediction; only a
    /// difference past this tolerance does.
    pub outcome_consistency_tolerance: f32,
}

impl Default for AssociativeMemoryConfig {
    fn default() -> Self {
        Self {
            capacity: 64,
            decay_per_tick: 0.001,
            reinforcement_amount: 0.1,
            match_threshold: 0.05,
            outcome_consistency_tolerance: 0.15,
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
    /// `outcome` at `tick`. A matching existing association always has
    /// its stored outcome updated to the latest observation (so
    /// `predict` always reflects the most recent value) — but strength
    /// only *increases* when the new outcome is consistent with the
    /// previous one (within `outcome_consistency_tolerance`); an
    /// inconsistent outcome *decreases* strength by the same amount
    /// instead. This is what makes strength a measure of how reliably
    /// a signature predicts a given outcome, not merely how often it's
    /// been observed. A novel signature is learned as a new
    /// association, evicting the weakest one first if at capacity.
    pub fn observe(&mut self, signature: SensorySignature, outcome: f32, tick: u64) {
        if let Some(idx) = self.find_matching_index(&signature) {
            let entry = &mut self.entries[idx];
            let is_consistent =
                (outcome - entry.outcome).abs() <= self.config.outcome_consistency_tolerance;
            entry.strength = if is_consistent {
                (entry.strength + self.config.reinforcement_amount).min(1.0)
            } else {
                (entry.strength - self.config.reinforcement_amount).max(0.0)
            };
            entry.outcome = outcome;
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
    /// `match_threshold`. Strength reflects both how often an
    /// association has been observed *and* how consistent those
    /// observed outcomes have been with each other (within
    /// `outcome_consistency_tolerance`) — a signature reliably followed
    /// by the same outcome climbs toward 1.0, while one followed by
    /// wildly different outcomes each time is pulled back down, even
    /// at equal exposure count. [`predict`](Self::predict) still only
    /// ever reflects the single most recent observation, regardless of
    /// strength (see `docs/mechanics/memory.md`).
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
    fn strength_climbs_with_repeated_consistent_reinforcement() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.5, 0);
        let after_one = mem.strength_for(&signature(1.0)).unwrap();
        // Reinforced three more times with the SAME outcome — strength
        // climbs, since every observation is consistent with the last.
        mem.observe(signature(1.0), 0.5, 1);
        mem.observe(signature(1.0), 0.5, 2);
        mem.observe(signature(1.0), 0.5, 3);
        let after_four = mem.strength_for(&signature(1.0)).unwrap();
        assert!(
            after_four > after_one,
            "strength should climb with repeated consistent exposure: {after_one} -> {after_four}"
        );
        assert_eq!(mem.predict(&signature(1.0)), Some(0.5));
    }

    #[test]
    fn strength_drops_with_repeated_inconsistent_reinforcement() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.5, 0);
        let after_one = mem.strength_for(&signature(1.0)).unwrap();
        // Reinforced three more times with a wildly DIFFERENT outcome
        // each time — strength is pulled down, not up, despite the
        // repeated exposure.
        mem.observe(signature(1.0), -0.9, 1);
        mem.observe(signature(1.0), 3.3, 2);
        mem.observe(signature(1.0), 0.0, 3);
        let after_four = mem.strength_for(&signature(1.0)).unwrap();
        assert!(
            after_four < after_one,
            "strength should drop with repeated inconsistent exposure: {after_one} -> {after_four}"
        );
        // predict() still only ever reflects the most recent outcome,
        // regardless of how weak/strong the association now is.
        assert_eq!(mem.predict(&signature(1.0)), Some(0.0));
    }

    #[test]
    fn strength_reflects_outcome_consistency_not_just_exposure_count() {
        let mut consistent = AssociativeMemory::new(AssociativeMemoryConfig::default());
        let mut inconsistent = AssociativeMemory::new(AssociativeMemoryConfig::default());

        // Exactly four observations each, same signature in both cases.
        for (tick, outcome) in [0.5, 0.5, 0.5, 0.5].into_iter().enumerate() {
            consistent.observe(signature(1.0), outcome, tick as u64);
        }
        for (tick, outcome) in [0.5, -0.9, 3.3, 0.0].into_iter().enumerate() {
            inconsistent.observe(signature(1.0), outcome, tick as u64);
        }

        let consistent_strength = consistent.strength_for(&signature(1.0)).unwrap();
        let inconsistent_strength = inconsistent.strength_for(&signature(1.0)).unwrap();
        assert!(
            consistent_strength > inconsistent_strength,
            "equal exposure count should no longer mean equal strength: \
             consistent={consistent_strength} inconsistent={inconsistent_strength}"
        );
    }

    #[test]
    fn strength_never_leaves_the_zero_to_one_bound_under_sustained_inconsistency() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig::default());
        mem.observe(signature(1.0), 0.0, 0);
        for i in 1..200u64 {
            // Alternate wildly so every step after the first is
            // "inconsistent" with the one before it.
            let outcome = if i % 2 == 0 { 10.0 } else { -10.0 };
            mem.observe(signature(1.0), outcome, i);
            let strength = mem.strength_for(&signature(1.0)).unwrap();
            assert!(
                (0.0..=1.0).contains(&strength),
                "strength left its documented bound: {strength}"
            );
        }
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
            ..Default::default()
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
