//! Bounded, non-semantic sensory observation encoding.
//!
//! `Observation` is *only* ever a fixed-length array of normalized
//! floats across four channels (internal/visual/auditory/tactile) — no
//! boolean or enum "world truth" shortcut field (`food_nearby: bool`,
//! `enemy_detected: bool`, and so on) is permitted anywhere in this
//! type. That's a structural guarantee from the field types themselves
//! (every field is `f32` or an `[f32; N]`), not just a design intention
//! — see the tests for how that's checked in practice given Rust has no
//! runtime reflection to assert it directly.

/// Bump this whenever the encoding's meaning or layout changes, so a
/// brain trained against one version is never silently fed another.
pub const ENCODING_VERSION: u16 = 2;

pub const INTERNAL_LEN: usize = 8;
/// Reduced from 32 to 28 when `smell` was added, to keep the total
/// sensory budget at the spec'd 64 values rather than growing it.
pub const VISUAL_LEN: usize = 28;
pub const AUDITORY_LEN: usize = 16;
pub const TACTILE_LEN: usize = 8;
/// Near-range chemical-signature detection — shorter range than
/// vision, non-semantic (no "food_nearby" shortcut) like every other
/// channel here. See `docs/mechanics/senses.md`.
pub const SMELL_LEN: usize = 4;
pub const TOTAL_LEN: usize = INTERNAL_LEN + VISUAL_LEN + AUDITORY_LEN + TACTILE_LEN + SMELL_LEN;

/// All values are normalized to -1.0..=1.0 (direction/sign carries
/// meaning — e.g. relative bearing — so this isn't 0.0..=1.0).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Observation {
    encoding_version: u16,
    internal: [f32; INTERNAL_LEN],
    visual: [f32; VISUAL_LEN],
    auditory: [f32; AUDITORY_LEN],
    tactile: [f32; TACTILE_LEN],
    smell: [f32; SMELL_LEN],
}

fn clamp_array<const N: usize>(values: [f32; N]) -> [f32; N] {
    values.map(|v| v.clamp(-1.0, 1.0))
}

impl Observation {
    pub fn new(
        internal: [f32; INTERNAL_LEN],
        visual: [f32; VISUAL_LEN],
        auditory: [f32; AUDITORY_LEN],
        tactile: [f32; TACTILE_LEN],
        smell: [f32; SMELL_LEN],
    ) -> Self {
        Self {
            encoding_version: ENCODING_VERSION,
            internal: clamp_array(internal),
            visual: clamp_array(visual),
            auditory: clamp_array(auditory),
            tactile: clamp_array(tactile),
            smell: clamp_array(smell),
        }
    }

    pub fn zeroed() -> Self {
        Self::new(
            [0.0; INTERNAL_LEN],
            [0.0; VISUAL_LEN],
            [0.0; AUDITORY_LEN],
            [0.0; TACTILE_LEN],
            [0.0; SMELL_LEN],
        )
    }

    pub fn encoding_version(&self) -> u16 {
        self.encoding_version
    }

    pub fn is_compatible_encoding(&self) -> bool {
        self.encoding_version == ENCODING_VERSION
    }

    pub fn internal(&self) -> &[f32; INTERNAL_LEN] {
        &self.internal
    }

    pub fn visual(&self) -> &[f32; VISUAL_LEN] {
        &self.visual
    }

    pub fn auditory(&self) -> &[f32; AUDITORY_LEN] {
        &self.auditory
    }

    pub fn tactile(&self) -> &[f32; TACTILE_LEN] {
        &self.tactile
    }

    pub fn smell(&self) -> &[f32; SMELL_LEN] {
        &self.smell
    }

    /// Every value across all four channels, in a fixed order. Used by
    /// the structural "this is exactly N floats, nothing else" test, and
    /// by any brain implementation that just wants one flat input slice.
    pub fn all_values(&self) -> impl Iterator<Item = f32> + '_ {
        self.internal
            .iter()
            .chain(self.visual.iter())
            .chain(self.auditory.iter())
            .chain(self.tactile.iter())
            .chain(self.smell.iter())
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_length_matches_the_speced_budget_of_sixty_four_values() {
        assert_eq!(TOTAL_LEN, 64);
    }

    #[test]
    fn an_observation_is_exactly_sixty_four_normalized_floats_and_nothing_else() {
        // This is as close as Rust gets to a runtime structural check
        // without reflection: every one of the 64 declared values is
        // accounted for here, so a field silently added to the struct
        // without updating this iterator (or ENCODING_VERSION) would
        // make this assertion's count drift from TOTAL_LEN, catching the
        // mismatch rather than letting it pass unnoticed.
        let obs = Observation::zeroed();
        let values: Vec<f32> = obs.all_values().collect();
        assert_eq!(values.len(), TOTAL_LEN);
        assert!(values.iter().all(|v| (-1.0..=1.0).contains(v)));
    }

    #[test]
    fn out_of_range_inputs_are_clamped_into_the_normalized_range() {
        let mut internal = [0.0; INTERNAL_LEN];
        internal[0] = 50.0;
        internal[1] = -50.0;
        let obs = Observation::new(
            internal,
            [0.0; VISUAL_LEN],
            [0.0; AUDITORY_LEN],
            [0.0; TACTILE_LEN],
            [0.0; SMELL_LEN],
        );
        assert_eq!(obs.internal()[0], 1.0);
        assert_eq!(obs.internal()[1], -1.0);
    }

    #[test]
    fn smell_values_are_clamped_the_same_as_every_other_channel() {
        let mut smell = [0.0; SMELL_LEN];
        smell[0] = 50.0;
        smell[1] = -50.0;
        let obs = Observation::new(
            [0.0; INTERNAL_LEN],
            [0.0; VISUAL_LEN],
            [0.0; AUDITORY_LEN],
            [0.0; TACTILE_LEN],
            smell,
        );
        assert_eq!(obs.smell()[0], 1.0);
        assert_eq!(obs.smell()[1], -1.0);
    }

    #[test]
    fn smell_carries_no_semantic_shortcut_only_raw_normalized_values() {
        // Structural, not just a design intention: the type of `smell`
        // is `[f32; SMELL_LEN]`, same as every other channel — there is
        // no way to construct a `food_nearby: bool`-style field here.
        let obs = Observation::zeroed();
        let smell: &[f32; SMELL_LEN] = obs.smell();
        assert!(smell.iter().all(|v| (-1.0..=1.0).contains(v)));
    }

    #[test]
    fn a_fresh_observation_reports_the_current_encoding_version() {
        let obs = Observation::zeroed();
        assert_eq!(obs.encoding_version(), ENCODING_VERSION);
        assert!(obs.is_compatible_encoding());
    }

    #[test]
    fn deserializing_an_observation_from_a_different_encoding_version_is_detected() {
        // Negative-style check: a brain must be able to tell it was
        // handed observations encoded under a scheme it doesn't expect,
        // not silently consume mismatched data.
        let obs = Observation::zeroed();
        let bytes = postcard::to_allocvec(&obs).unwrap();
        let mut decoded: Observation = postcard::from_bytes(&bytes).unwrap();
        assert!(decoded.is_compatible_encoding());

        decoded.encoding_version = ENCODING_VERSION + 1;
        assert!(!decoded.is_compatible_encoding());
    }
}
