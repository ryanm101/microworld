//! Arbitrary vocal signals (SPEC-communication-social.md §26.2). **No
//! predefined meaning is attached to any signal** — only physical
//! properties exist in this type. If a signal comes to predict
//! anything, that association lives entirely in an individual's own
//! associative memory (`memory::AssociativeMemory`), learned from
//! experience — never declared here. There is deliberately no
//! `enum Meaning { Danger, Food }` anywhere in this crate.

use identifiers::RegionId;
use motor::LocalPosition;

/// Dimensionality of the acoustic signature vector. The source spec's
/// `VocalSignal` code example uses 8 and notes "or more, per source
/// doc's scaling plan" — kept as a compile-time constant (not runtime
/// config) because every signature in a running world must be the same
/// length to be comparable at all.
pub const SIGNATURE_DIM: usize = 8;

/// How many *canonical* signatures exist in the starting repertoire.
/// Matches the source spec's initial proposal (section 26.2: "8
/// distinguishable arbitrary vocal signals"). An individual vocalises
/// by choosing one of these — the repertoire is what makes 8 signals
/// *distinguishable* rather than 8 arbitrary floats that might collide.
pub const DEFAULT_REPERTOIRE_SIZE: usize = 8;

/// Which canonical signature was produced. This is just an index into
/// the repertoire — `SignalId(3)` is not "danger," it is sound #3.
/// Nothing in this type carries or implies what, if anything, it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalId(pub u8);

/// A fixed repertoire of canonical, mutually-distinguishable acoustic
/// signatures. Deterministic given a seed, so a world's signal
/// repertoire is reproducible like everything else in this project.
#[derive(Debug, Clone)]
pub struct SignalRepertoire {
    signatures: Vec<[f32; SIGNATURE_DIM]>,
}

impl SignalRepertoire {
    /// Builds a repertoire of `size` signatures, each a unit-ish vector
    /// in a distinct, evenly-spaced direction of signature space (one
    /// "hot" dimension cycled across `SIGNATURE_DIM`, scaled slightly
    /// differently per repertoire index so that `size > SIGNATURE_DIM`
    /// still produces numerically distinct vectors rather than exact
    /// repeats). This is an arbitrary construction — nothing about
    /// *which* vector gets which index carries meaning.
    pub fn new(size: usize) -> Self {
        assert!(
            size > 0,
            "a signal repertoire must contain at least one signature"
        );
        let signatures = (0..size)
            .map(|index| {
                let mut signature = [0.0_f32; SIGNATURE_DIM];
                let hot = index % SIGNATURE_DIM;
                let cycle = (index / SIGNATURE_DIM) as f32;
                signature[hot] = 1.0 + 0.1 * cycle;
                signature
            })
            .collect();
        Self { signatures }
    }

    pub fn default_size() -> Self {
        Self::new(DEFAULT_REPERTOIRE_SIZE)
    }

    pub fn len(&self) -> usize {
        self.signatures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.signatures.is_empty()
    }

    /// The acoustic signature for a given [`SignalId`]. Returns `None`
    /// for an out-of-range id rather than panicking — a brain proposing
    /// an invalid signal id is a malformed intent, not a crash.
    pub fn signature_for(&self, id: SignalId) -> Option<[f32; SIGNATURE_DIM]> {
        self.signatures.get(id.0 as usize).copied()
    }
}

/// A single vocalisation event: physical properties only, nothing
/// semantic. `acoustic_signature` is carried on the signal itself
/// (rather than looked up again by listeners) so propagation/decoding
/// never needs to assume both sides share one `SignalRepertoire`
/// instance — matching how real sound works (the waveform travels, not
/// an index into the speaker's private vocabulary).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VocalSignal {
    pub signal_id: SignalId,
    pub acoustic_signature: [f32; SIGNATURE_DIM],
    pub source_region: RegionId,
    pub source_position: LocalPosition,
    pub intensity: f32,
    pub duration_ticks: u16,
}

impl VocalSignal {
    pub fn vocalise(
        repertoire: &SignalRepertoire,
        signal_id: SignalId,
        source_region: RegionId,
        source_position: LocalPosition,
        intensity: f32,
        duration_ticks: u16,
    ) -> Option<Self> {
        let acoustic_signature = repertoire.signature_for(signal_id)?;
        Some(Self {
            signal_id,
            acoustic_signature,
            source_region,
            source_position,
            intensity,
            duration_ticks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::RegionId;

    #[test]
    fn repertoire_of_default_size_produces_distinct_signatures() {
        let repertoire = SignalRepertoire::default_size();
        assert_eq!(repertoire.len(), DEFAULT_REPERTOIRE_SIZE);
        let mut seen = Vec::new();
        for i in 0..repertoire.len() as u8 {
            let signature = repertoire.signature_for(SignalId(i)).unwrap();
            assert!(
                !seen.contains(&signature),
                "signature for id {i} duplicates an earlier one: {signature:?}"
            );
            seen.push(signature);
        }
    }

    #[test]
    fn out_of_range_signal_id_is_rejected_not_panicking() {
        let repertoire = SignalRepertoire::default_size();
        assert_eq!(
            repertoire.signature_for(SignalId(DEFAULT_REPERTOIRE_SIZE as u8)),
            None
        );
    }

    #[test]
    fn vocalising_an_invalid_signal_id_returns_none_instead_of_panicking() {
        let repertoire = SignalRepertoire::default_size();
        let result = VocalSignal::vocalise(
            &repertoire,
            SignalId(200),
            RegionId::new(0),
            LocalPosition { x: 0, y: 0 },
            1.0,
            10,
        );
        assert_eq!(result, None);
    }

    #[test]
    fn vocalising_a_valid_signal_id_carries_the_repertoires_signature() {
        let repertoire = SignalRepertoire::default_size();
        let signal = VocalSignal::vocalise(
            &repertoire,
            SignalId(2),
            RegionId::new(0),
            LocalPosition { x: 4, y: 4 },
            0.8,
            5,
        )
        .unwrap();
        assert_eq!(
            signal.acoustic_signature,
            repertoire.signature_for(SignalId(2)).unwrap()
        );
    }

    /// This test exists specifically to enforce the spec's boundary: a
    /// `VocalSignal` must be constructible and usable without ever
    /// naming what it "means." If this crate ever grows a
    /// `Meaning`/`SignalPurpose`-shaped type, this test (and the doc
    /// comment above it) are the thing that should make that change
    /// visibly wrong in review.
    #[test]
    fn a_vocal_signal_carries_no_semantic_payload() {
        let repertoire = SignalRepertoire::default_size();
        let signal = VocalSignal::vocalise(
            &repertoire,
            SignalId(0),
            RegionId::new(0),
            LocalPosition { x: 0, y: 0 },
            1.0,
            1,
        )
        .unwrap();
        // Everything observable about `signal` is a physical property:
        // signature, intensity, duration, position. There is no field
        // (and never should be) that answers "what does this signal
        // refer to" — that question has no type to ask here.
        let VocalSignal {
            signal_id: _,
            acoustic_signature: _,
            source_region: _,
            source_position: _,
            intensity: _,
            duration_ticks: _,
        } = signal;
    }
}
