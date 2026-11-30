//! Shared `Brain` trait and supporting types (SPEC-survival-learning.md
//! Code Style section). Every brain implementation (`brain-random`,
//! `brain-tabular`, and future architectures) implements this one
//! trait, the same way `Transport`/`Storage` are the shared interfaces
//! for Phase A's infrastructure — so a tick loop or checkpoint can hold
//! `&mut dyn Brain` without knowing which concrete architecture it is.

use motor::{ActionIntent, ActionKind, Direction};
use senses::Observation;

/// Canonical, fixed enumeration of every concrete action a `Brain` may
/// propose. Order is stable and defines each action's index — tabular
/// brains key their Q-table on this index, so reordering this array
/// would silently invalidate every previously-persisted Q-table. If
/// this ever needs to change, bump a version alongside it.
///
/// The 8 `Vocalise` entries correspond to this project's default
/// vocal-signal repertoire size (`communication::DEFAULT_REPERTOIRE_SIZE`
/// — duplicated here as a literal rather than a dependency, since
/// `brain-api` otherwise has no reason to depend on `communication`;
/// if that repertoire size ever changes, this array's `Vocalise`
/// entries must be updated to match). They were appended at the end,
/// not inserted among the existing 13, so every previously-assigned
/// index is unchanged — the exact invariant this const's own doc
/// comment above requires when growing it.
pub const ALL_ACTIONS: [ActionKind; 27] = [
    ActionKind::Move(Direction::North),
    ActionKind::Move(Direction::South),
    ActionKind::Move(Direction::East),
    ActionKind::Move(Direction::West),
    ActionKind::Rotate(Direction::North),
    ActionKind::Rotate(Direction::South),
    ActionKind::Rotate(Direction::East),
    ActionKind::Rotate(Direction::West),
    ActionKind::Grasp,
    ActionKind::Release,
    ActionKind::Ingest,
    ActionKind::Rest,
    ActionKind::NoOp,
    ActionKind::Vocalise(0),
    ActionKind::Vocalise(1),
    ActionKind::Vocalise(2),
    ActionKind::Vocalise(3),
    ActionKind::Vocalise(4),
    ActionKind::Vocalise(5),
    ActionKind::Vocalise(6),
    ActionKind::Vocalise(7),
    // Appended at the end, same invariant as the Vocalise block above:
    // every previously-assigned index (0-20) is unchanged.
    ActionKind::Strike(Direction::North),
    ActionKind::Strike(Direction::South),
    ActionKind::Strike(Direction::East),
    ActionKind::Strike(Direction::West),
    ActionKind::Manipulate,
    ActionKind::PhysicalInteraction,
];

/// The index of `action` within [`ALL_ACTIONS`].
///
/// # Panics
/// Panics if `action` is somehow not one of the 13 variants enumerated
/// in `ALL_ACTIONS` — which should be unreachable for any `ActionKind`
/// constructed through the `motor` crate's own public API, since that
/// enum has exactly this many variants today. A future `motor` release
/// that adds another variant without updating `ALL_ACTIONS` here would
/// hit this panic rather than silently miscounting it.
pub fn action_index(action: ActionKind) -> usize {
    ALL_ACTIONS
        .iter()
        .position(|a| *a == action)
        .expect("ALL_ACTIONS must enumerate every ActionKind variant")
}

/// A single SARSA-style transition: the state and action taken, the
/// reward received, and the *next* state and the action that will
/// actually be taken there (on-policy) — or `terminal = true` if the
/// individual died/episode ended, in which case `next_action` and
/// `next_observation` are ignored and the future value is treated as
/// zero (SPEC-survival-learning.md §21.2: "For terminal states: Future
/// action value = 0").
#[derive(Debug, Clone)]
pub struct Experience {
    pub observation: Observation,
    pub action: ActionIntent,
    pub reward: f32,
    pub next_observation: Observation,
    pub next_action: Option<ActionIntent>,
    pub terminal: bool,
}

/// Which concrete brain architecture produced a [`BrainSnapshot`]'s
/// `payload`. A checkpoint/restore path dispatches on this tag to know
/// how to deserialize `payload` without needing a `dyn`-safe
/// deserialize-into-trait-object mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum BrainArchitecture {
    Random,
    Tabular,
    Linear,
    FeedForward,
    Recurrent,
}

/// Opaque, architecture-tagged serialized brain state, suitable for
/// embedding in a checkpoint. `payload` is whatever `postcard` bytes
/// the concrete brain's own internal state serializes to — this crate
/// doesn't know or care what's inside it beyond the tag.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BrainSnapshot {
    pub architecture: BrainArchitecture,
    pub payload: Vec<u8>,
}

/// Human-observable summary of one action's learned value, decoded
/// from a [`BrainSnapshot`]. What "value" means depends on the
/// architecture (a Q-value for `Tabular`, an output-layer weight
/// magnitude for the neural architectures) — this type doesn't try to
/// unify the *meaning*, only give an observer a consistent per-action
/// shape to render. `action_index` indexes [`ALL_ACTIONS`].
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionValueStats {
    pub action_index: usize,
    pub mean_abs: f32,
    pub max_abs: f32,
    pub min_abs: f32,
}

/// Human-observable decode of a [`BrainSnapshot`], produced by each
/// brain crate's own `summarize` function (not by this crate — this
/// crate only defines the shared *shape*; each architecture knows its
/// own wire format). `Random` brains have no learned state, so their
/// summary is legitimately empty — never fabricated.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CognitiveSummary {
    pub architecture: BrainArchitecture,
    /// Number of distinct learned (state, action) entries, for
    /// architectures with a discrete table (`Tabular`). `None` for
    /// architectures with no such notion (dense weight matrices,
    /// or no learned state at all).
    pub learned_entries: Option<usize>,
    /// One entry per action that has learned value data, ordered by
    /// `action_index`. Empty for `Random`.
    pub per_action: Vec<ActionValueStats>,
}

/// An individual's decision-making and learning mechanism.
///
/// `decide` may propose *any* [`ActionIntent`] — legality is enforced
/// entirely by `motor::evaluate_action`, never by the brain itself (a
/// brain cannot and must not be trusted to self-censor).
pub trait Brain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent;
    fn learn(&mut self, experience: &Experience);
    fn snapshot(&self) -> BrainSnapshot;
}

/// A small, hand-rolled, deterministic PRNG (xorshift64*), consistent
/// with this project's established convention (see `protocol`'s
/// hand-rolled CRC-32, `transport`'s xorshift64* in `simulated.rs`) of
/// avoiding a new dependency when a few lines suffice and determinism
/// given a seed is all that's actually required.
#[derive(Debug, Clone)]
pub struct Xorshift64Rng {
    state: u64,
}

impl Xorshift64Rng {
    /// A seed of exactly zero would make xorshift64 degenerate (it
    /// stays zero forever), so it's nudged to a fixed nonzero value —
    /// deterministically, not randomly, so this is still fully
    /// reproducible given the same input seed.
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E3779B97F4A7C15 } else { seed },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    /// A value in `0.0..1.0`.
    pub fn next_f32_unit(&mut self) -> f32 {
        // 24 bits is exactly f32's mantissa precision, so every bit
        // drawn actually contributes to the result.
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }

    /// A uniformly-distributed index in `0..len`.
    pub fn next_index(&mut self, len: usize) -> usize {
        (self.next_u64() as usize) % len
    }
}

/// Innate (not learned) wariness toward a closing, salient stimulus.
///
/// This is a decision-time veto layer applied *after* any `Brain`
/// proposes an action, not a change to brain internals — it works
/// identically regardless of architecture. It never inspects what the
/// stimulus *is* (no semantic shortcut): callers pass only
/// `stimulus_direction` (a raw relative bearing, e.g. from a sensed
/// entity's position) and `closing_salience` (a raw, non-semantic
/// 0.0..=1.0 strength — e.g. derived from how fast apparent distance is
/// shrinking tick-over-tick), the same kind of bare signature already
/// used by `communication::VocalSignal`/`biology::AppearanceSignature`.
///
/// See `docs/mechanics/innate-wariness.md` for the full design and why
/// this produces learned override as an *emergent* property rather
/// than something this function has to track itself.
pub struct InnateWarinessConfig {
    /// Veto probability at maximum salience and zero risk tolerance.
    /// Scaled down by salience and by risk_tolerance before use.
    pub base_override_probability: f32,
    /// Below this salience, no veto is attempted at all.
    pub salience_threshold: f32,
}

impl Default for InnateWarinessConfig {
    fn default() -> Self {
        Self {
            base_override_probability: 0.6,
            salience_threshold: 0.2,
        }
    }
}

fn direction_vector(direction: Direction) -> (f32, f32) {
    match direction {
        Direction::North => (0.0, -1.0),
        Direction::South => (0.0, 1.0),
        Direction::East => (1.0, 0.0),
        Direction::West => (-1.0, 0.0),
    }
}

/// Whether `kind` moves toward `stimulus_direction` (a raw bearing, not
/// necessarily normalized — only its sign matters here).
fn approaches_stimulus(kind: ActionKind, stimulus_direction: (f32, f32)) -> bool {
    match kind {
        ActionKind::Move(direction) => {
            let (dx, dy) = direction_vector(direction);
            dx * stimulus_direction.0 + dy * stimulus_direction.1 > 0.0
        }
        _ => false,
    }
}

/// Apply innate wariness to `proposed`. With probability
/// `config.base_override_probability * closing_salience * (1.0 -
/// risk_tolerance)` (only considered at all once `closing_salience`
/// clears `config.salience_threshold`, and only for actions that
/// actually approach the stimulus), replaces `proposed` with
/// [`ActionKind::NoOp`] — a freeze response, always legal, never a
/// semantic "flee" action. Otherwise returns `proposed` unchanged.
///
/// This never removes an action from what the brain is *capable* of
/// proposing next tick — the brain's own policy is never touched. A
/// brain whose learned policy increasingly favors approaching (because
/// real experience shows it pays off) proposes that action far more
/// often regardless of this function's fixed veto rate, so the
/// *observed* approach rate rises with learning even though the veto
/// formula itself never changes — overridability is an emergent
/// consequence of normal learning, not a feature this function tracks.
pub fn apply_innate_wariness(
    proposed: ActionIntent,
    stimulus_direction: (f32, f32),
    closing_salience: f32,
    risk_tolerance: f32,
    config: &InnateWarinessConfig,
    rng: &mut Xorshift64Rng,
) -> ActionIntent {
    let salience = closing_salience.clamp(0.0, 1.0);
    if salience < config.salience_threshold {
        return proposed;
    }
    if !approaches_stimulus(proposed.kind, stimulus_direction) {
        return proposed;
    }
    let risk_tolerance = risk_tolerance.clamp(0.0, 1.0);
    let veto_probability =
        (config.base_override_probability * salience * (1.0 - risk_tolerance)).clamp(0.0, 1.0);
    if rng.next_f32_unit() < veto_probability {
        ActionIntent {
            kind: ActionKind::NoOp,
        }
    } else {
        proposed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_actions_has_no_duplicate_entries() {
        for (i, a) in ALL_ACTIONS.iter().enumerate() {
            for (j, b) in ALL_ACTIONS.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "ALL_ACTIONS[{i}] duplicates ALL_ACTIONS[{j}]");
                }
            }
        }
    }

    #[test]
    fn action_index_round_trips_every_entry_in_all_actions() {
        for (expected_index, action) in ALL_ACTIONS.iter().enumerate() {
            assert_eq!(action_index(*action), expected_index);
        }
    }

    #[test]
    fn all_actions_covers_every_direction_for_move_and_rotate() {
        // There is no way to construct an out-of-enum ActionKind in
        // safe Rust (ALL_ACTIONS is already exhaustive over today's
        // enum), so the panic path in `action_index` can't be exercised
        // directly. This test instead pins the exhaustiveness property
        // that matters: every Direction appears under both Move and
        // Rotate, so a future ActionKind variant is the only way this
        // count could silently fall out of sync with motor's real enum.
        for direction in [
            Direction::North,
            Direction::South,
            Direction::East,
            Direction::West,
        ] {
            assert!(ALL_ACTIONS.contains(&ActionKind::Move(direction)));
            assert!(ALL_ACTIONS.contains(&ActionKind::Rotate(direction)));
            assert!(ALL_ACTIONS.contains(&ActionKind::Strike(direction)));
        }
        assert!(ALL_ACTIONS.contains(&ActionKind::Manipulate));
        assert!(ALL_ACTIONS.contains(&ActionKind::PhysicalInteraction));
        assert_eq!(ALL_ACTIONS.len(), 27);
    }

    #[test]
    fn all_actions_includes_every_vocalise_index_in_the_default_repertoire() {
        for signal_index in 0u8..8 {
            assert!(
                ALL_ACTIONS.contains(&ActionKind::Vocalise(signal_index)),
                "ALL_ACTIONS is missing Vocalise({signal_index})"
            );
        }
    }

    #[test]
    fn vocalise_entries_were_appended_not_inserted_among_existing_actions() {
        // Growing ALL_ACTIONS must never change any existing entry's
        // index — this project's tabular brains persist Q-tables keyed
        // on that index, so reordering would silently corrupt restored
        // state. The original 13 non-Vocalise actions must still
        // occupy indices 0..13, in their original order.
        let original_13 = [
            ActionKind::Move(Direction::North),
            ActionKind::Move(Direction::South),
            ActionKind::Move(Direction::East),
            ActionKind::Move(Direction::West),
            ActionKind::Rotate(Direction::North),
            ActionKind::Rotate(Direction::South),
            ActionKind::Rotate(Direction::East),
            ActionKind::Rotate(Direction::West),
            ActionKind::Grasp,
            ActionKind::Release,
            ActionKind::Ingest,
            ActionKind::Rest,
            ActionKind::NoOp,
        ];
        assert_eq!(ALL_ACTIONS[0..13], original_13);
    }

    #[test]
    fn brain_snapshot_round_trips_through_postcard() {
        let snapshot = BrainSnapshot {
            architecture: BrainArchitecture::Tabular,
            payload: vec![1, 2, 3, 4],
        };
        let bytes = postcard::to_allocvec(&snapshot).unwrap();
        let decoded: BrainSnapshot = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.architecture, snapshot.architecture);
        assert_eq!(decoded.payload, snapshot.payload);
    }

    #[test]
    fn xorshift_rng_is_deterministic_given_the_same_seed() {
        let mut a = Xorshift64Rng::new(42);
        let mut b = Xorshift64Rng::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn xorshift_rng_different_seeds_diverge() {
        let mut a = Xorshift64Rng::new(1);
        let mut b = Xorshift64Rng::new(2);
        let sequence_a: Vec<u64> = (0..20).map(|_| a.next_u64()).collect();
        let sequence_b: Vec<u64> = (0..20).map(|_| b.next_u64()).collect();
        assert_ne!(sequence_a, sequence_b);
    }

    #[test]
    fn xorshift_rng_zero_seed_does_not_degenerate() {
        let mut rng = Xorshift64Rng::new(0);
        let first = rng.next_u64();
        let second = rng.next_u64();
        assert_ne!(first, 0);
        assert_ne!(first, second);
    }

    #[test]
    fn next_f32_unit_stays_within_the_documented_range() {
        let mut rng = Xorshift64Rng::new(7);
        for _ in 0..1000 {
            let v = rng.next_f32_unit();
            assert!((0.0..1.0).contains(&v), "{v} out of range");
        }
    }

    #[test]
    fn next_index_never_returns_an_out_of_range_value() {
        let mut rng = Xorshift64Rng::new(99);
        for _ in 0..1000 {
            let idx = rng.next_index(ALL_ACTIONS.len());
            assert!(idx < ALL_ACTIONS.len());
        }
    }

    fn veto_rate(risk_tolerance: f32, salience: f32, seed_base: u64, trials: u64) -> f32 {
        let config = InnateWarinessConfig::default();
        let approaching = ActionIntent {
            kind: ActionKind::Move(Direction::North),
        };
        let stimulus_north = (0.0, -1.0);
        let mut vetoed = 0u64;
        for i in 0..trials {
            let mut rng = Xorshift64Rng::new(seed_base + i);
            let result = apply_innate_wariness(
                approaching,
                stimulus_north,
                salience,
                risk_tolerance,
                &config,
                &mut rng,
            );
            if result.kind == ActionKind::NoOp {
                vetoed += 1;
            }
        }
        vetoed as f32 / trials as f32
    }

    #[test]
    fn low_risk_tolerance_shows_more_innate_avoidance_than_high_risk_tolerance() {
        // Same proposed action, same salient/closing stimulus, no brain
        // or learning involved at all — isolates that the bias itself
        // is innate (present from the very first decision), not
        // something that has to be learned first.
        let cautious = veto_rate(0.1, 1.0, 1000, 2000);
        let bold = veto_rate(0.9, 1.0, 2000, 2000);
        assert!(
            cautious > bold + 0.2,
            "expected low risk_tolerance to veto much more often: cautious={cautious}, bold={bold}"
        );
    }

    #[test]
    fn below_salience_threshold_never_vetoes() {
        let rate = veto_rate(0.0, 0.0, 42, 500);
        assert_eq!(
            rate, 0.0,
            "sub-threshold salience must never trigger a veto"
        );
    }

    #[test]
    fn an_action_that_does_not_approach_the_stimulus_is_never_vetoed() {
        let config = InnateWarinessConfig::default();
        let away = ActionIntent {
            kind: ActionKind::Move(Direction::South),
        };
        let stimulus_north = (0.0, -1.0);
        for i in 0..200 {
            let mut rng = Xorshift64Rng::new(500 + i);
            let result = apply_innate_wariness(away, stimulus_north, 1.0, 0.0, &config, &mut rng);
            assert_eq!(
                result.kind,
                ActionKind::Move(Direction::South),
                "moving away from the stimulus must never be vetoed, even at max salience/min risk tolerance"
            );
        }
    }

    #[test]
    fn veto_never_exceeds_the_configured_maximum_even_at_full_salience_and_zero_risk_tolerance() {
        // Point (c): this is a *soft* bias — it must remain possible,
        // never a hard rule that removes the option outright.
        let rate = veto_rate(0.0, 1.0, 3000, 5000);
        assert!(
            rate < 1.0,
            "a probabilistic veto must never reach 100%: got {rate}"
        );
        assert!(
            (rate - InnateWarinessConfig::default().base_override_probability).abs() < 0.05,
            "at salience=1.0 and risk_tolerance=0.0, the observed veto rate should match base_override_probability closely: got {rate}"
        );
    }
}
