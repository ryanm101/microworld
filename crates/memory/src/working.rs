//! Short-term working memory: a bounded FIFO buffer of recent items
//! (observations, actions — the caller decides what `T` is).

use std::collections::VecDeque;

/// Bounded capacity. Default of 8 is a starting point, not a measured
/// value — tune per experiment.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkingMemoryConfig {
    pub capacity: usize,
}

impl Default for WorkingMemoryConfig {
    fn default() -> Self {
        Self { capacity: 8 }
    }
}

/// Bounded FIFO buffer. Pushing past capacity evicts the oldest entry —
/// deterministic, not a random or LRU policy.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkingMemory<T> {
    capacity: usize,
    entries: VecDeque<T>,
}

impl<T> WorkingMemory<T> {
    pub fn new(config: WorkingMemoryConfig) -> Self {
        assert!(
            config.capacity > 0,
            "working memory capacity must be positive"
        );
        Self {
            capacity: config.capacity,
            entries: VecDeque::with_capacity(config.capacity),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Pushes the newest item. If already at capacity, the oldest
    /// entry is evicted first.
    pub fn push(&mut self, item: T) {
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(item);
    }

    /// Oldest-to-newest iteration order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter()
    }

    pub fn most_recent(&self) -> Option<&T> {
        self.entries.back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_is_never_exceeded_under_sustained_pushes() {
        let mut mem = WorkingMemory::new(WorkingMemoryConfig { capacity: 3 });
        for i in 0..1000 {
            mem.push(i);
            assert!(mem.len() <= 3);
        }
        assert_eq!(mem.len(), 3);
    }

    #[test]
    fn eviction_on_overflow_is_deterministically_oldest_first() {
        let mut mem = WorkingMemory::new(WorkingMemoryConfig { capacity: 2 });
        mem.push(1);
        mem.push(2);
        mem.push(3); // evicts 1
        let remaining: Vec<_> = mem.iter().copied().collect();
        assert_eq!(remaining, vec![2, 3]);
    }

    #[test]
    fn most_recent_reflects_the_last_push() {
        let mut mem = WorkingMemory::new(WorkingMemoryConfig::default());
        mem.push("a");
        mem.push("b");
        assert_eq!(mem.most_recent(), Some(&"b"));
    }

    #[test]
    #[should_panic(expected = "capacity must be positive")]
    fn zero_capacity_is_rejected_rather_than_silently_discarding_everything() {
        let _ = WorkingMemory::<i32>::new(WorkingMemoryConfig { capacity: 0 });
    }

    #[test]
    fn a_populated_memory_round_trips_through_serialization_in_order() {
        let mut mem = WorkingMemory::new(WorkingMemoryConfig { capacity: 3 });
        mem.push(1);
        mem.push(2);
        mem.push(3);
        let bytes = postcard::to_allocvec(&mem).unwrap();
        let decoded: WorkingMemory<i32> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
    }
}
