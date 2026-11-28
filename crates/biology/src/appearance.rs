//! Physically perceivable appearance signature, derived from
//! [`Traits`](crate::Traits) (SPEC-survival-learning.md §18.2 /
//! §19's "shape, colour or appearance signature" sensory category).
//!
//! This exists to close a real architectural violation: individual
//! recognition (`social::recognition::RecognitionMemory`) used to take
//! another individual's real [`identifiers::IndividualId`] directly —
//! an internal administrative identifier no sensory system could ever
//! actually perceive. "No omniscient inhabitants" means recognition
//! has to work the way `communication::VocalSignal` already does:
//! through a perceivable signature, not a database key.
//!
//! An appearance signature is deterministic and stable for an
//! individual's entire life (the same traits always produce the same
//! signature), which is what makes "I've seen this one before"
//! meaningful at all — but it is **not** guaranteed unique. Two
//! individuals with similar-enough traits can produce signatures close
//! enough to be mistaken for one another at a normal recognition
//! threshold. That's intentional: perfect recognition-by-appearance
//! isn't physically plausible, and this project treats "individuals
//! occasionally misrecognise each other" as more honest than silent
//! ID-based perfection, not as a bug to paper over.

use crate::Traits;

/// Dimensionality of the appearance signature, matching this project's
/// established `acoustic_signature` convention
/// (`communication::signal::SIGNATURE_DIM`) for the same reason: every
/// signature in a running world must be the same length to be
/// comparable at all.
pub const APPEARANCE_SIGNATURE_DIM: usize = 8;

/// A perceivable appearance signature. Two signatures are compared by
/// Euclidean distance (see [`AppearanceSignature::distance`]), never
/// by exact equality — appearance-based recognition is inherently
/// approximate.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AppearanceSignature(pub [f32; APPEARANCE_SIGNATURE_DIM]);

impl AppearanceSignature {
    /// Euclidean distance between two signatures. `0.0` only when
    /// every component matches exactly.
    pub fn distance(&self, other: &AppearanceSignature) -> f32 {
        self.0
            .iter()
            .zip(other.0.iter())
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>()
            .sqrt()
    }
}

/// Derives a stable appearance signature from an individual's inherited
/// traits. Deterministic: the same `Traits` value always produces the
/// same signature, which is what makes an individual recognizable as
/// "the same one" across repeated encounters.
///
/// Only the traits a bystander could plausibly notice by looking are
/// used — `strength`, `endurance`, `movement_speed`, `sensory_acuity`,
/// `curiosity`, `aggression`, `sociability`, `risk_tolerance` (build,
/// gait, alertness, demeanor). `metabolic_efficiency`, `fertility`, and
/// `lifespan_ticks` are deliberately excluded: nothing about an
/// individual's metabolism, fertility, or lifespan is something another
/// individual could see from the outside, so including them would
/// smuggle non-perceivable information back into a "perceivable"
/// signature — the same mistake this fix is removing.
pub fn derive_appearance_signature(traits: &Traits) -> AppearanceSignature {
    AppearanceSignature([
        traits.strength,
        traits.endurance,
        traits.movement_speed,
        traits.sensory_acuity,
        traits.curiosity,
        traits.aggression,
        traits.sociability,
        traits.risk_tolerance,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Traits;

    fn traits_with(strength: f32, endurance: f32) -> Traits {
        Traits::new(
            strength, endurance, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, 0.5,
        )
    }

    #[test]
    fn the_same_traits_always_derive_the_same_signature() {
        let a = derive_appearance_signature(&traits_with(0.3, 0.7));
        let b = derive_appearance_signature(&traits_with(0.3, 0.7));
        assert_eq!(a, b, "identical traits must produce an identical signature");
    }

    #[test]
    fn different_traits_derive_different_signatures() {
        let a = derive_appearance_signature(&traits_with(0.3, 0.7));
        let b = derive_appearance_signature(&traits_with(0.9, 0.1));
        assert_ne!(a, b);
        assert!(a.distance(&b) > 0.0);
    }

    #[test]
    fn distance_to_self_is_zero() {
        let a = derive_appearance_signature(&traits_with(0.42, 0.1));
        assert_eq!(a.distance(&a), 0.0);
    }

    #[test]
    fn metabolic_efficiency_fertility_and_lifespan_do_not_affect_appearance() {
        // These traits are not plausibly visible from the outside — the
        // signature must not vary with them, or it would be smuggling
        // non-perceivable information back in.
        let a = Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.1, 20_000.0, 0.1);
        let b = Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.9, 90_000.0, 0.9);
        assert_eq!(
            derive_appearance_signature(&a),
            derive_appearance_signature(&b),
            "metabolic_efficiency/lifespan/fertility differences must not leak into appearance"
        );
    }
}
