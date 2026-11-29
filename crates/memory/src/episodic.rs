//! Episodic memory: bounded recollection of specific significant past
//! experiences (SPEC's master doc §23.4) — distinct from
//! `AssociativeMemory` (a running sensory-signature -> outcome
//! prediction) and `SpatialMemory` (a running location -> salience
//! map). An episode is a single dated event: what was perceived, what
//! was done, what happened, and how significant it felt, at a
//! specific place and tick — not an aggregate.

use crate::associative::SensorySignature;
use crate::spatial::Location;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EpisodicMemoryConfig {
    pub capacity: usize,
}

impl Default for EpisodicMemoryConfig {
    fn default() -> Self {
        Self { capacity: 16 }
    }
}

/// A single remembered event. `action` is a raw action index (this
/// crate has no dependency on `motor`, same reasoning as
/// `brain-tabular` keying its Q-table on `action_index` rather than
/// `ActionKind` directly — the caller's concern, not this crate's).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Episode {
    pub observation_signature: SensorySignature,
    pub action: u8,
    pub outcome: f32,
    pub emotional_salience: f32,
    pub tick: u64,
    pub relative_location: Location,
}

/// Bounded set of remembered episodes. Same deterministic
/// weakest-first eviction policy as `AssociativeMemory`/`SpatialMemory`
/// — here, "weakest" means lowest `emotional_salience`, ties broken by
/// oldest `tick` first, then insertion order, so eviction is fully
/// deterministic given the same sequence of `remember` calls.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EpisodicMemory {
    config: EpisodicMemoryConfig,
    entries: Vec<Episode>,
}

impl EpisodicMemory {
    pub fn new(config: EpisodicMemoryConfig) -> Self {
        assert!(
            config.capacity > 0,
            "episodic memory capacity must be positive"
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

    /// Records a new episode, evicting the weakest existing one first
    /// if at capacity. Every call always appends a new entry — unlike
    /// `AssociativeMemory`/`SpatialMemory`, episodes are discrete dated
    /// events, not a running value to reinforce in place.
    pub fn remember(&mut self, episode: Episode) {
        if self.entries.len() >= self.config.capacity {
            self.evict_weakest();
        }
        let mut clamped = episode;
        clamped.emotional_salience = clamped.emotional_salience.clamp(0.0, 1.0);
        self.entries.push(clamped);
    }

    fn evict_weakest(&mut self) {
        let idx = self
            .entries
            .iter()
            .enumerate()
            .min_by(|(i1, e1), (i2, e2)| {
                e1.emotional_salience
                    .partial_cmp(&e2.emotional_salience)
                    .expect("emotional_salience is never NaN")
                    .then(e1.tick.cmp(&e2.tick))
                    .then(i1.cmp(i2))
            })
            .map(|(idx, _)| idx)
            .expect("entries is non-empty when evicting");
        self.entries.remove(idx);
    }

    /// All remembered episodes — bounded by `capacity`, never a full
    /// history.
    pub fn episodes(&self) -> &[Episode] {
        &self.entries
    }

    /// The single most emotionally salient remembered episode, if any.
    pub fn most_salient(&self) -> Option<&Episode> {
        self.entries.iter().max_by(|a, b| {
            a.emotional_salience
                .partial_cmp(&b.emotional_salience)
                .expect("emotional_salience is never NaN")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(tick: u64, salience: f32) -> Episode {
        Episode {
            observation_signature: [0.0; 8],
            action: 0,
            outcome: 0.0,
            emotional_salience: salience,
            tick,
            relative_location: (0, 0),
        }
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_novel_episodes() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig { capacity: 5 });
        for i in 0..200 {
            mem.remember(episode(i, 0.5));
            assert!(mem.len() <= 5);
        }
        assert_eq!(mem.len(), 5);
    }

    #[test]
    fn eviction_removes_the_lowest_salience_episode_first() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig { capacity: 2 });
        mem.remember(episode(0, 0.9)); // strong
        mem.remember(episode(1, 0.1)); // weak — should be evicted first
        mem.remember(episode(2, 0.5)); // triggers eviction of the weak one
        let ticks: Vec<u64> = mem.episodes().iter().map(|e| e.tick).collect();
        assert!(
            ticks.contains(&0) && ticks.contains(&2) && !ticks.contains(&1),
            "the lowest-salience episode (tick 1) must be the one evicted, got {ticks:?}"
        );
    }

    #[test]
    fn salience_is_clamped_into_zero_to_one_even_with_an_out_of_range_input() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig::default());
        mem.remember(episode(0, 50.0));
        mem.remember(episode(1, -50.0));
        assert_eq!(mem.episodes()[0].emotional_salience, 1.0);
        assert_eq!(mem.episodes()[1].emotional_salience, 0.0);
    }

    #[test]
    fn most_salient_returns_the_single_strongest_episode() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig::default());
        mem.remember(episode(0, 0.2));
        mem.remember(episode(1, 0.9));
        mem.remember(episode(2, 0.5));
        assert_eq!(mem.most_salient().unwrap().tick, 1);
    }

    #[test]
    fn most_salient_on_an_empty_memory_returns_none() {
        let mem = EpisodicMemory::new(EpisodicMemoryConfig::default());
        assert_eq!(mem.most_salient(), None);
    }

    #[test]
    fn never_exposes_more_than_the_bounded_set_it_holds() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig { capacity: 3 });
        for i in 0..1000 {
            mem.remember(episode(i, 0.1));
        }
        assert_eq!(mem.episodes().len(), 3);
    }

    #[test]
    fn round_trips_through_postcard() {
        let mut mem = EpisodicMemory::new(EpisodicMemoryConfig { capacity: 4 });
        mem.remember(Episode {
            observation_signature: [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            action: 3,
            outcome: 0.42,
            emotional_salience: 0.75,
            tick: 123,
            relative_location: (5, -3),
        });
        let bytes = postcard::to_allocvec(&mem).unwrap();
        let restored: EpisodicMemory = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(restored.episodes(), mem.episodes());
    }
}
