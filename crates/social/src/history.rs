//! Bounded social interaction history (SPEC-communication-social.md
//! §27-28, Success Criterion 4: "produce measurable social interaction
//! history"). Same capacity-bounded discipline as `RecognitionMemory`/
//! `memory::AssociativeMemory`, but a history is a *log* of distinct
//! past events, not a per-individual aggregate — there's no "refresh"
//! concept here (an event already happened, it doesn't get more recent
//! by happening again). Eviction is therefore strict FIFO: the oldest
//! recorded event is dropped first when at capacity.

use identifiers::IndividualId;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InteractionHistoryConfig {
    /// Maximum number of past interactions remembered at once.
    pub capacity: usize,
}

impl Default for InteractionHistoryConfig {
    fn default() -> Self {
        Self { capacity: 64 }
    }
}

/// What kind of interaction occurred, and its magnitude. Deliberately
/// just the physical fact (amount transferred / amount of injury) —
/// no "cooperative"/"hostile" label is attached here; that's an
/// observational interpretation, not part of the record itself.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum InteractionKind {
    ResourceTransfer { amount: f32 },
    Injury { amount: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InteractionRecord {
    pub other: IndividualId,
    pub kind: InteractionKind,
    pub tick: u64,
}

/// Bounded, FIFO-eviction log of past interactions for one individual.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InteractionHistory {
    config: InteractionHistoryConfig,
    records: Vec<InteractionRecord>,
}

impl InteractionHistory {
    pub fn new(config: InteractionHistoryConfig) -> Self {
        assert!(
            config.capacity > 0,
            "interaction history capacity must be positive"
        );
        Self {
            config,
            records: Vec::with_capacity(config.capacity),
        }
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Record one interaction. If already at capacity, the oldest
    /// (first-recorded) entry is evicted first, deterministically.
    pub fn record(&mut self, other: IndividualId, kind: InteractionKind, tick: u64) {
        if self.records.len() >= self.config.capacity {
            self.records.remove(0);
        }
        self.records.push(InteractionRecord { other, kind, tick });
    }

    /// All currently-remembered records, oldest first.
    pub fn records(&self) -> &[InteractionRecord] {
        &self.records
    }

    /// How many records involve `individual`, counting both kinds.
    pub fn count_with(&self, individual: IndividualId) -> usize {
        self.records
            .iter()
            .filter(|r| r.other == individual)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    #[test]
    fn a_fresh_history_is_empty() {
        let history = InteractionHistory::new(InteractionHistoryConfig::default());
        assert!(history.is_empty());
        assert_eq!(history.len(), 0);
    }

    #[test]
    fn recording_an_interaction_is_retrievable() {
        let mut history = InteractionHistory::new(InteractionHistoryConfig::default());
        history.record(id(1), InteractionKind::ResourceTransfer { amount: 2.0 }, 10);
        assert_eq!(history.len(), 1);
        assert_eq!(history.count_with(id(1)), 1);
        assert_eq!(history.records()[0].tick, 10);
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_interactions() {
        let config = InteractionHistoryConfig { capacity: 5 };
        let mut history = InteractionHistory::new(config);
        for n in 0..200 {
            history.record(id(n), InteractionKind::Injury { amount: 0.1 }, n);
            assert!(
                history.len() <= config.capacity,
                "interaction history exceeded its configured capacity at tick {n}"
            );
        }
        assert_eq!(history.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_fifo_oldest_record_goes_first() {
        let config = InteractionHistoryConfig { capacity: 2 };
        let mut history = InteractionHistory::new(config);
        history.record(id(1), InteractionKind::ResourceTransfer { amount: 1.0 }, 10);
        history.record(id(2), InteractionKind::ResourceTransfer { amount: 1.0 }, 20);
        // At capacity; a third record forces an eviction of the oldest.
        history.record(id(3), InteractionKind::ResourceTransfer { amount: 1.0 }, 30);

        assert_eq!(
            history.count_with(id(1)),
            0,
            "oldest record should be evicted"
        );
        assert_eq!(history.count_with(id(2)), 1);
        assert_eq!(history.count_with(id(3)), 1);
    }

    #[test]
    fn repeated_interactions_with_the_same_individual_each_get_their_own_record() {
        let mut history = InteractionHistory::new(InteractionHistoryConfig::default());
        history.record(id(1), InteractionKind::Injury { amount: 0.2 }, 1);
        history.record(id(1), InteractionKind::ResourceTransfer { amount: 3.0 }, 2);
        assert_eq!(history.count_with(id(1)), 2);
        assert_eq!(history.len(), 2);
    }
}
