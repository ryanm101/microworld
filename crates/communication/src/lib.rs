//! Arbitrary vocal signals and their physical propagation
//! (SPEC-communication-social.md). No predefined meaning exists
//! anywhere in this crate — see `signal`'s module doc for the
//! boundary this enforces and why.

mod association;
mod propagation;
mod signal;

pub use association::observe_signal_outcome;
pub use propagation::{perceive, PerceivedSignal, PropagationConfig};
pub use signal::{SignalId, SignalRepertoire, VocalSignal, DEFAULT_REPERTOIRE_SIZE, SIGNATURE_DIM};
