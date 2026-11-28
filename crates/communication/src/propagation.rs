//! Signal propagation: how a [`VocalSignal`] attenuates with distance,
//! and whether a given listener can perceive it at all.
//!
//! Two things this module enforces deliberately, per
//! SPEC-communication-social.md's Boundaries ("keep signal propagation
//! physically grounded ... no global broadcast"):
//! - A signal is never audible outside its source region. Cross-region
//!   hearing isn't modeled yet; if that's ever added it should be an
//!   explicit, documented extension here, not an accidental side effect
//!   of some other change.
//! - Perceived intensity strictly decreases with distance and reaches
//!   exactly zero (inaudible, not "very quiet") beyond `max_range`.

use crate::signal::VocalSignal;
use identifiers::RegionId;
use motor::LocalPosition;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropagationConfig {
    /// Distance (in tiles) beyond which a signal is never audible,
    /// regardless of its original intensity.
    pub max_range: f32,
    /// Perceived intensity below this is treated as inaudible — avoids
    /// listeners "hearing" an infinitesimal trace of every signal ever
    /// produced in the region.
    pub min_perceptible_intensity: f32,
}

impl Default for PropagationConfig {
    fn default() -> Self {
        Self {
            max_range: 20.0,
            min_perceptible_intensity: 0.05,
        }
    }
}

/// A signal as perceived by a specific listener: the original
/// signature is unchanged (sound doesn't become a *different* sound
/// quieter — it becomes the same sound, fainter), but intensity is
/// attenuated by distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PerceivedSignal {
    pub signal_id: crate::signal::SignalId,
    pub acoustic_signature: [f32; crate::signal::SIGNATURE_DIM],
    pub perceived_intensity: f32,
    pub distance: f32,
}

fn distance(a: LocalPosition, b: LocalPosition) -> f32 {
    let dx = a.x as f32 - b.x as f32;
    let dy = a.y as f32 - b.y as f32;
    (dx * dx + dy * dy).sqrt()
}

/// Whether `listener` (in `listener_region`, at `listener_position`)
/// perceives `signal` at all, and at what attenuated intensity.
///
/// Attenuation is linear: intensity falls off proportionally with
/// distance from `signal.intensity` at distance 0 to exactly 0 at
/// `config.max_range`. This is the simplest model that satisfies
/// "strictly decreases, reaches exactly zero at a bound" — swap for an
/// inverse-square or other curve here if a future experiment needs it;
/// nothing outside this function assumes linearity.
pub fn perceive(
    signal: &VocalSignal,
    listener_region: RegionId,
    listener_position: LocalPosition,
    config: &PropagationConfig,
) -> Option<PerceivedSignal> {
    if listener_region != signal.source_region {
        return None;
    }

    let distance = distance(signal.source_position, listener_position);
    if distance >= config.max_range {
        return None;
    }

    let falloff = 1.0 - (distance / config.max_range);
    let perceived_intensity = signal.intensity * falloff;
    if perceived_intensity < config.min_perceptible_intensity {
        return None;
    }

    Some(PerceivedSignal {
        signal_id: signal.signal_id,
        acoustic_signature: signal.acoustic_signature,
        perceived_intensity,
        distance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::{SignalId, SignalRepertoire, VocalSignal};

    fn signal_at(region: RegionId, position: LocalPosition, intensity: f32) -> VocalSignal {
        let repertoire = SignalRepertoire::default_size();
        VocalSignal::vocalise(&repertoire, SignalId(0), region, position, intensity, 1).unwrap()
    }

    #[test]
    fn a_listener_at_the_source_perceives_full_intensity() {
        let region = RegionId::new(0);
        let source = LocalPosition { x: 10, y: 10 };
        let signal = signal_at(region, source, 1.0);
        let perceived = perceive(&signal, region, source, &PropagationConfig::default()).unwrap();
        assert_eq!(perceived.distance, 0.0);
        assert!((perceived.perceived_intensity - 1.0).abs() < 1e-6);
    }

    #[test]
    fn intensity_strictly_decreases_as_distance_increases() {
        let region = RegionId::new(0);
        let source = LocalPosition { x: 0, y: 0 };
        let signal = signal_at(region, source, 1.0);
        let config = PropagationConfig::default();

        let near = perceive(&signal, region, LocalPosition { x: 1, y: 0 }, &config).unwrap();
        let far = perceive(&signal, region, LocalPosition { x: 5, y: 0 }, &config).unwrap();
        assert!(
            far.perceived_intensity < near.perceived_intensity,
            "farther listener ({}) should perceive less than nearer listener ({})",
            far.perceived_intensity,
            near.perceived_intensity
        );
    }

    #[test]
    fn a_signal_beyond_max_range_is_completely_inaudible() {
        let region = RegionId::new(0);
        let source = LocalPosition { x: 0, y: 0 };
        let signal = signal_at(region, source, 1.0);
        let config = PropagationConfig {
            max_range: 10.0,
            min_perceptible_intensity: 0.0,
        };
        let listener = LocalPosition { x: 11, y: 0 };
        assert_eq!(perceive(&signal, region, listener, &config), None);
    }

    #[test]
    fn a_signal_never_crosses_into_a_different_region_no_global_broadcast() {
        let source_region = RegionId::new(0);
        let other_region = RegionId::new(1);
        let position = LocalPosition { x: 0, y: 0 };
        let signal = signal_at(source_region, position, 1.0);
        let config = PropagationConfig {
            max_range: 1_000_000.0,
            min_perceptible_intensity: 0.0,
        };
        assert_eq!(
            perceive(&signal, other_region, position, &config),
            None,
            "identical position in a different region must still be inaudible"
        );
    }

    #[test]
    fn perceived_intensity_below_the_threshold_is_treated_as_inaudible() {
        let region = RegionId::new(0);
        let source = LocalPosition { x: 0, y: 0 };
        let signal = signal_at(region, source, 1.0);
        let config = PropagationConfig {
            max_range: 100.0,
            min_perceptible_intensity: 0.9,
        };
        // At distance 50/100 the linear falloff gives ~0.5 intensity,
        // below the 0.9 threshold — must be inaudible even though it's
        // well within max_range.
        let listener = LocalPosition { x: 50, y: 0 };
        assert_eq!(perceive(&signal, region, listener, &config), None);
    }
}
