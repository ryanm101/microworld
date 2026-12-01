//! Bounded memory systems (SPEC-survival-learning.md §23): working
//! memory, associative memory, spatial memory, and episodic memory.
//! Every type here is capacity-bounded with deterministic eviction —
//! no unbounded growth, and no individual ever holds more than a
//! fixed-size slice of its own experience (never the complete world
//! map or history).

mod associative;
mod episodic;
mod spatial;
mod working;

pub use associative::{AssociativeMemory, AssociativeMemoryConfig, SensorySignature};
pub use episodic::{Episode, EpisodicMemory, EpisodicMemoryConfig};
pub use spatial::{Location, SpatialMemory, SpatialMemoryConfig};
pub use working::{WorkingMemory, WorkingMemoryConfig};

/// Removes and returns the index of the "weakest" entry in `entries`,
/// where `key` maps an entry to `(primary_strength, recency)` — e.g.
/// `(strength, last_used_tick)`. The entry with the lowest primary
/// value is evicted; ties are broken by the lowest recency value, then
/// by the lowest insertion index. This is the shared deterministic
/// eviction policy used identically by `AssociativeMemory`,
/// `SpatialMemory`, and `EpisodicMemory` — each weighs a different pair
/// of fields, but "weakest, then oldest, then earliest" is the same
/// rule everywhere.
pub(crate) fn evict_weakest<T>(entries: &mut Vec<T>, key: impl Fn(&T) -> (f32, u64)) {
    let idx = entries
        .iter()
        .enumerate()
        .min_by(|(i1, e1), (i2, e2)| {
            let (strength1, recency1) = key(e1);
            let (strength2, recency2) = key(e2);
            strength1
                .partial_cmp(&strength2)
                .expect("eviction key is never NaN")
                .then(recency1.cmp(&recency2))
                .then(i1.cmp(i2))
        })
        .map(|(idx, _)| idx)
        .expect("entries is non-empty when evicting");
    entries.remove(idx);
}
