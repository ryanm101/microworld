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
