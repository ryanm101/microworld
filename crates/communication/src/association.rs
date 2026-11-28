//! Wiring a perceived signal into an individual's own associative
//! memory (SPEC-communication-social.md §26.3): "An individual may
//! learn that a repeated sound predicts a particular sensory
//! experience." This module contains no learning logic of its own —
//! `memory::AssociativeMemory` already does the learning — it exists
//! only to document and name the one integration point: which part of
//! a [`PerceivedSignal`](crate::propagation::PerceivedSignal) becomes
//! the memory key.

use crate::propagation::PerceivedSignal;
use memory::AssociativeMemory;

/// Records that `perceived` was followed by `outcome` at `tick`.
///
/// The signal's `acoustic_signature` is used verbatim as the memory
/// key, with no transformation — `communication::SIGNATURE_DIM` and
/// `memory::SensorySignature` are both `[f32; 8]` by construction, so
/// "the sound itself" and "what associative memory stores" are the
/// same bytes, not two representations kept in sync by convention.
/// `outcome` is caller-supplied rather than computed here because this
/// crate has no opinion on what counts as an outcome worth learning —
/// callers typically pass a real `biology::reward::calculate_reward`
/// result, but nothing here requires that.
pub fn observe_signal_outcome(
    memory: &mut AssociativeMemory,
    perceived: &PerceivedSignal,
    outcome: f32,
    tick: u64,
) {
    memory.observe(perceived.acoustic_signature, outcome, tick);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::{SignalId, SIGNATURE_DIM};
    use memory::AssociativeMemoryConfig;

    fn perceived_with_signature(signature: [f32; SIGNATURE_DIM]) -> PerceivedSignal {
        PerceivedSignal {
            signal_id: SignalId(0),
            acoustic_signature: signature,
            perceived_intensity: 1.0,
            distance: 0.0,
        }
    }

    #[test]
    fn the_perceived_signals_own_acoustic_signature_is_used_as_the_memory_key_unchanged() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            match_threshold: 0.0001,
            ..Default::default()
        });
        let signature = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        let perceived = perceived_with_signature(signature);

        observe_signal_outcome(&mut mem, &perceived, 0.75, 0);

        // Querying with the exact same signature bytes must find the
        // entry — if this module silently transformed the signature
        // before storing it, this would fail.
        assert_eq!(mem.predict(&signature), Some(0.75));
    }

    #[test]
    fn repeated_observation_of_the_same_perceived_signal_reinforces_one_entry() {
        let mut mem = AssociativeMemory::new(AssociativeMemoryConfig {
            match_threshold: 0.0001,
            ..Default::default()
        });
        let perceived = perceived_with_signature([1.0; SIGNATURE_DIM]);

        observe_signal_outcome(&mut mem, &perceived, 0.5, 0);
        observe_signal_outcome(&mut mem, &perceived, 0.9, 1);

        assert_eq!(
            mem.len(),
            1,
            "same signature should reinforce, not duplicate"
        );
        assert_eq!(mem.predict(&perceived.acoustic_signature), Some(0.9));
    }
}
