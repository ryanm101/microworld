//! Spatial memory: bounded recollection of specific locations and how
//! salient they were (SPEC-survival-learning.md §23.3). Individuals
//! must never receive the complete map — this type only ever holds a
//! bounded set of individually-learned locations, never a world grid.

/// A remembered location, relative to wherever the individual's own
/// coordinate system places it (not necessarily global coordinates —
/// that's the caller's concern, not this crate's).
pub type Location = (i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpatialMemoryConfig {
    pub capacity: usize,
    pub decay_per_tick: f32,
    pub reinforcement_amount: f32,
}

impl Default for SpatialMemoryConfig {
    fn default() -> Self {
        Self {
            capacity: 32,
            decay_per_tick: 0.001,
            reinforcement_amount: 0.1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct Place {
    location: Location,
    salience: f32,
    last_visited_tick: u64,
}

/// Bounded set of remembered locations. Same deterministic
/// weakest-first eviction policy as `AssociativeMemory`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpatialMemory {
    config: SpatialMemoryConfig,
    entries: Vec<Place>,
}

impl SpatialMemory {
    pub fn new(config: SpatialMemoryConfig) -> Self {
        assert!(
            config.capacity > 0,
            "spatial memory capacity must be positive"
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

    /// Records (or reinforces) that `location` was visited/observed at
    /// `tick` with the given `salience` (e.g. how biologically
    /// significant the event there was).
    pub fn remember(&mut self, location: Location, salience: f32, tick: u64) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.location == location) {
            entry.salience = (entry.salience + salience).max(entry.salience);
            entry.salience = (entry.salience + self.config.reinforcement_amount).min(1.0);
            entry.last_visited_tick = tick;
            return;
        }
        if self.entries.len() >= self.config.capacity {
            self.evict_weakest();
        }
        self.entries.push(Place {
            location,
            salience: salience.clamp(0.0, 1.0),
            last_visited_tick: tick,
        });
    }

    fn evict_weakest(&mut self) {
        let idx = self
            .entries
            .iter()
            .enumerate()
            .min_by(|(i1, e1), (i2, e2)| {
                e1.salience
                    .partial_cmp(&e2.salience)
                    .expect("salience is never NaN")
                    .then(e1.last_visited_tick.cmp(&e2.last_visited_tick))
                    .then(i1.cmp(i2))
            })
            .map(|(idx, _)| idx)
            .expect("entries is non-empty when evicting");
        self.entries.remove(idx);
    }

    pub fn decay(&mut self) {
        for entry in &mut self.entries {
            entry.salience = (entry.salience - self.config.decay_per_tick).max(0.0);
        }
    }

    pub fn recall(&self, location: Location) -> Option<f32> {
        self.entries
            .iter()
            .find(|e| e.location == location)
            .map(|e| e.salience)
    }

    /// The single most salient remembered location, if any — e.g. "the
    /// best place I know of to go," used to bias movement decisions.
    /// `None` on an empty memory, not a panic.
    pub fn strongest(&self) -> Option<(Location, f32)> {
        self.entries
            .iter()
            .max_by(|a, b| {
                a.salience
                    .partial_cmp(&b.salience)
                    .expect("salience is never NaN")
            })
            .map(|e| (e.location, e.salience))
    }

    /// All remembered locations — bounded by `capacity`, never the
    /// full world map.
    pub fn known_locations(&self) -> impl Iterator<Item = Location> + '_ {
        self.entries.iter().map(|e| e.location)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_is_never_exceeded_under_sustained_novel_locations() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig {
            capacity: 5,
            ..Default::default()
        });
        for i in 0..200 {
            mem.remember((i, i), 0.5, i as u64);
            assert!(mem.len() <= 5);
        }
        assert_eq!(mem.len(), 5);
    }

    #[test]
    fn never_exposes_more_than_the_bounded_set_it_holds() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig {
            capacity: 3,
            ..Default::default()
        });
        for i in 0..1000 {
            mem.remember((i, 0), 0.1, i as u64);
        }
        assert_eq!(
            mem.known_locations().count(),
            3,
            "must never leak the full map"
        );
    }

    #[test]
    fn revisiting_a_known_location_reinforces_it_instead_of_duplicating() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig::default());
        mem.remember((1, 1), 0.2, 0);
        mem.remember((1, 1), 0.2, 1);
        assert_eq!(mem.len(), 1);
    }

    #[test]
    fn eviction_on_overflow_removes_the_weakest_location_deterministically() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig {
            capacity: 2,
            reinforcement_amount: 0.1,
            ..Default::default()
        });
        mem.remember((1, 1), 0.9, 0);
        mem.remember((2, 2), 0.1, 1);
        mem.remember((3, 3), 0.9, 2); // forces eviction
        assert_eq!(
            mem.recall((2, 2)),
            None,
            "weakest location should be evicted"
        );
        assert!(mem.recall((1, 1)).is_some());
        assert!(mem.recall((3, 3)).is_some());
    }

    #[test]
    fn recalling_an_unknown_location_returns_none() {
        let mem = SpatialMemory::new(SpatialMemoryConfig::default());
        assert_eq!(mem.recall((42, 42)), None);
    }

    #[test]
    fn strongest_returns_the_single_most_salient_location() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig::default());
        mem.remember((1, 1), 0.2, 0);
        mem.remember((5, 5), 0.9, 1);
        mem.remember((3, 3), 0.5, 2);
        let (location, salience) = mem.strongest().unwrap();
        assert_eq!(location, (5, 5));
        assert!(salience > 0.8);
    }

    #[test]
    fn strongest_on_an_empty_memory_returns_none() {
        let mem = SpatialMemory::new(SpatialMemoryConfig::default());
        assert_eq!(mem.strongest(), None);
    }

    #[test]
    fn a_populated_memory_round_trips_through_serialization_with_recall_intact() {
        let mut mem = SpatialMemory::new(SpatialMemoryConfig::default());
        mem.remember((1, 1), 0.5, 0);
        mem.remember((2, 2), 0.3, 1);
        let bytes = postcard::to_allocvec(&mem).unwrap();
        let decoded: SpatialMemory = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.len(), 2);
        assert!(decoded.recall((1, 1)).is_some());
        assert!(decoded.recall((2, 2)).is_some());
    }
}
