//! Lifetime brain-architecture conversion (SPEC-cognitive-evolution.md
//! §24.7): an explicit, versioned brain-swap, not an implicit side
//! effect of some generic "upgrade" call.
//!
//! Two genuinely different cases, both real, neither pretending to be
//! the other:
//!
//! - **Same architecture** (`current.architecture == target`): this is
//!   a real snapshot/restore round trip through that architecture's
//!   own `from_snapshot` — every learned weight/Q-value is preserved
//!   exactly. `weights_transferred` is `true`.
//! - **Different architecture**: no weight-level distillation is
//!   implemented. Each architecture crate (tabular/linear/feed-forward/
//!   recurrent) has a fundamentally different internal representation
//!   (a Q-table vs. dense weight matrices vs. a frozen reservoir), and
//!   building a real distillation pass (replaying the old brain's
//!   policy to train the new one on matched observations) is separate,
//!   substantial work this task doesn't attempt. The new brain starts
//!   fresh — a real, working brain of the target architecture, just
//!   with no inherited policy. `weights_transferred` is `false`,
//!   **always** reported accurately, never glossed over. This is the
//!   honest "best-effort — transfer what's compatible, start fresh on
//!   what isn't" outcome the source spec explicitly allows.

use brain_api::{Brain, BrainArchitecture, BrainSnapshot};
use brain_feed_forward::FeedForwardBrain;
use brain_linear::LinearBrain;
use brain_random::RandomBrain;
use brain_recurrent::RecurrentBrain;
use brain_tabular::TabularBrain;

/// A record of one conversion event — what happened, not just what was
/// requested. Meant to be logged/checkpointed alongside the result so
/// "this individual's brain architecture changed" is auditable history,
/// not a silent mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrainConversionRecord {
    pub from_architecture: BrainArchitecture,
    pub to_architecture: BrainArchitecture,
    /// `true` only for the same-architecture case. Always accurate —
    /// never reports `true` for a cross-architecture conversion just
    /// because *something* was preserved at a shallower level.
    pub weights_transferred: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BrainConversionError {
    #[error("current snapshot tagged {architecture:?} could not be decoded: {reason}")]
    CorruptSourceSnapshot {
        architecture: BrainArchitecture,
        reason: String,
    },
}

/// Converts `current` to a brain of `target` architecture.
///
/// - Validates first, by attempting to decode `current` through its
///   *own* tagged architecture, before doing anything else — a
///   corrupt/truncated source snapshot fails cleanly here, rather than
///   silently producing a brain with nonsense state (SPEC §24.7 step 5,
///   "validate behavioural compatibility", read narrowly but honestly:
///   this validates that the source is decodable, not that the new
///   policy behaves like the old one, since no policy transfer happens
///   across architectures to validate in the first place).
/// - `seed` seeds the target brain's own RNG (exploration, reservoir
///   initialisation, etc.) — irrelevant for the same-architecture case,
///   since `from_snapshot` restores deterministic weights, not RNG
///   state that matters post-restore.
pub fn convert_brain(
    current: &BrainSnapshot,
    target: BrainArchitecture,
    seed: u64,
) -> Result<(Box<dyn Brain>, BrainConversionRecord), BrainConversionError> {
    // Always validate the source decodes, even when converting to a
    // different architecture and discarding its weights — a corrupt
    // snapshot is a real problem worth surfacing, not something to
    // silently ignore just because we weren't going to use its payload.
    // This also doubles as the restored brain for the same-architecture
    // case below, so it's decoded only once.
    let restored = restore_same_architecture(current, seed)?;

    let record = BrainConversionRecord {
        from_architecture: current.architecture,
        to_architecture: target,
        weights_transferred: current.architecture == target,
    };

    let brain = if current.architecture == target {
        restored
    } else {
        fresh_architecture(target, seed)
    };

    Ok((brain, record))
}

fn restore_same_architecture(
    snapshot: &BrainSnapshot,
    seed: u64,
) -> Result<Box<dyn Brain>, BrainConversionError> {
    let decode_err = |reason: String| BrainConversionError::CorruptSourceSnapshot {
        architecture: snapshot.architecture,
        reason,
    };
    match snapshot.architecture {
        BrainArchitecture::Random => Ok(Box::new(RandomBrain::new(seed))),
        BrainArchitecture::Tabular => {
            TabularBrain::from_snapshot(snapshot, seed, Default::default())
                .map(|b| Box::new(b) as Box<dyn Brain>)
                .map_err(|e| decode_err(format!("{e:?}")))
        }
        BrainArchitecture::Linear => LinearBrain::from_snapshot(snapshot, seed, Default::default())
            .map(|b| Box::new(b) as Box<dyn Brain>)
            .map_err(|e| decode_err(format!("{e:?}"))),
        BrainArchitecture::FeedForward => {
            FeedForwardBrain::from_snapshot(snapshot, seed, Default::default())
                .map(|b| Box::new(b) as Box<dyn Brain>)
                .map_err(|e| decode_err(format!("{e:?}")))
        }
        BrainArchitecture::Recurrent => RecurrentBrain::from_snapshot(snapshot, Default::default())
            .map(|b| Box::new(b) as Box<dyn Brain>)
            .map_err(|e| decode_err(format!("{e:?}"))),
    }
}

/// Instantiates a brand-new, default-configured brain of `architecture`
/// — no prior state, used only for the cross-architecture "start
/// fresh" path. Infallible: every architecture's default construction
/// always succeeds.
fn fresh_architecture(architecture: BrainArchitecture, seed: u64) -> Box<dyn Brain> {
    match architecture {
        BrainArchitecture::Random => Box::new(RandomBrain::new(seed)),
        BrainArchitecture::Tabular => Box::new(TabularBrain::new(seed, Default::default())),
        BrainArchitecture::Linear => Box::new(LinearBrain::new(seed, Default::default())),
        BrainArchitecture::FeedForward => Box::new(FeedForwardBrain::new(seed, Default::default())),
        BrainArchitecture::Recurrent => Box::new(RecurrentBrain::new(seed, Default::default())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use motor::ActionKind;
    use senses::Observation;

    fn trained_tabular_snapshot() -> BrainSnapshot {
        let mut brain = TabularBrain::new(1, Default::default());
        let obs = Observation::zeroed();
        // Drive a handful of learn() calls so there's real, non-default
        // state to either preserve or discard.
        for _ in 0..20 {
            let action = brain.decide(&obs);
            brain.learn(&brain_api::Experience {
                observation: obs,
                action,
                reward: 1.0,
                next_observation: obs,
                next_action: Some(motor::ActionIntent {
                    kind: ActionKind::Rest,
                }),
                terminal: false,
            });
        }
        brain.snapshot()
    }

    #[test]
    fn same_architecture_conversion_preserves_every_learned_value_exactly() {
        let snapshot = trained_tabular_snapshot();
        let (converted, record) =
            convert_brain(&snapshot, BrainArchitecture::Tabular, 42).expect("should decode");
        assert!(record.weights_transferred);
        assert_eq!(record.from_architecture, BrainArchitecture::Tabular);
        assert_eq!(record.to_architecture, BrainArchitecture::Tabular);
        // The restored brain's own re-snapshot must byte-for-byte match
        // the original — not just "some fields look right".
        assert_eq!(converted.snapshot().payload, snapshot.payload);
    }

    #[test]
    fn cross_architecture_conversion_honestly_reports_no_weight_transfer() {
        let snapshot = trained_tabular_snapshot();
        let (converted, record) =
            convert_brain(&snapshot, BrainArchitecture::Linear, 7).expect("should convert");
        assert!(!record.weights_transferred);
        assert_eq!(record.from_architecture, BrainArchitecture::Tabular);
        assert_eq!(record.to_architecture, BrainArchitecture::Linear);
        assert_eq!(converted.snapshot().architecture, BrainArchitecture::Linear);
    }

    #[test]
    fn a_fresh_cross_architecture_brain_still_only_produces_legal_actions() {
        let snapshot = trained_tabular_snapshot();
        let (mut converted, _) =
            convert_brain(&snapshot, BrainArchitecture::FeedForward, 3).expect("should convert");
        let obs = Observation::zeroed();
        for _ in 0..20 {
            let action = converted.decide(&obs);
            assert!(brain_api::ALL_ACTIONS.contains(&action.kind));
        }
    }

    #[test]
    fn converting_to_random_discards_weights_and_produces_a_working_random_brain() {
        let snapshot = trained_tabular_snapshot();
        let (converted, record) =
            convert_brain(&snapshot, BrainArchitecture::Random, 5).expect("should convert");
        assert!(!record.weights_transferred);
        assert_eq!(converted.snapshot().architecture, BrainArchitecture::Random);
    }

    #[test]
    fn a_corrupted_source_snapshot_fails_cleanly_rather_than_producing_nonsense_state() {
        let mut snapshot = trained_tabular_snapshot();
        snapshot.payload.truncate(2); // corrupt it
        let result = convert_brain(&snapshot, BrainArchitecture::Linear, 1);
        assert!(matches!(
            result,
            Err(BrainConversionError::CorruptSourceSnapshot { architecture, .. })
                if architecture == BrainArchitecture::Tabular
        ));
    }

    #[test]
    fn a_corrupted_source_snapshot_fails_even_when_the_target_is_the_same_architecture() {
        let mut snapshot = trained_tabular_snapshot();
        snapshot.payload.truncate(2);
        let result = convert_brain(&snapshot, BrainArchitecture::Tabular, 1);
        assert!(result.is_err());
    }
}
