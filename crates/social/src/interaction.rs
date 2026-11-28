//! Direct physical interaction between two individuals:
//! voluntary resource transfer (C3.1) and aggression/injury (C3.2)
//! (SPEC-communication-social.md §28, Success Criterion 4).
//!
//! Both operations are *primitives* — they don't decide whether an
//! interaction is "cooperative" or "hostile", they just perform a
//! physically grounded effect (move resources, reduce health) and
//! return what actually happened. Any higher-level framing (theft,
//! generosity, warfare) is an observational interpretation layered on
//! top, not something this module asserts.

use biology::{BiologicalState, DeadIndividualError};

/// Voluntarily move up to `amount` of carried resources from `giver` to
/// `receiver`. Returns the amount actually transferred, which may be
/// less than requested if `giver` doesn't have that much — this never
/// fabricates resources, and never partially commits (either both
/// sides update, or neither does).
pub fn transfer_resources(
    giver: &mut BiologicalState,
    receiver: &mut BiologicalState,
    amount: f32,
) -> Result<f32, TransferError> {
    if amount < 0.0 {
        return Err(TransferError::NegativeAmount);
    }
    if !giver.is_alive() {
        return Err(TransferError::GiverDead);
    }
    if !receiver.is_alive() {
        return Err(TransferError::ReceiverDead);
    }

    let actual = amount.min(giver.carried_resources());

    // Both sides are already confirmed alive above, so these can only
    // fail if something mutates `giver`/`receiver` between the checks
    // and here — not possible with `&mut` exclusive borrows — but we
    // still propagate rather than .unwrap() to avoid a panic path if
    // that invariant is ever violated by a future refactor.
    giver
        .adjust_carried_resources(-actual)
        .map_err(|DeadIndividualError| TransferError::GiverDead)?;
    receiver
        .adjust_carried_resources(actual)
        .map_err(|DeadIndividualError| TransferError::ReceiverDead)?;

    Ok(actual)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransferError {
    #[error("transfer amount must not be negative")]
    NegativeAmount,
    #[error("giver is dead")]
    GiverDead,
    #[error("receiver is dead")]
    ReceiverDead,
}

/// Reduce `victim`'s health by `amount` (must be non-negative — this
/// function only ever harms, never heals; use `BiologicalState::
/// adjust_health` directly for anything else). Reuses `biology`'s own
/// bounds checking: health is clamped at zero, and death is handled by
/// `BiologicalState` itself, not duplicated here.
pub fn inflict_injury(victim: &mut BiologicalState, amount: f32) -> Result<(), InjuryError> {
    if amount < 0.0 {
        return Err(InjuryError::NegativeAmount);
    }
    victim
        .adjust_health(-amount)
        .map_err(|DeadIndividualError| InjuryError::VictimAlreadyDead)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InjuryError {
    #[error("injury amount must not be negative")]
    NegativeAmount,
    #[error("victim is already dead")]
    VictimAlreadyDead,
}

#[cfg(test)]
mod tests {
    use super::*;
    use biology::Sex;

    fn founder_with_resources(amount: f32) -> BiologicalState {
        let mut state = BiologicalState::founder(Sex::Female);
        state.adjust_carried_resources(amount).unwrap();
        state
    }

    #[test]
    fn transferring_moves_exactly_the_requested_amount_when_available() {
        let mut giver = founder_with_resources(10.0);
        let mut receiver = BiologicalState::founder(Sex::Male);

        let moved = transfer_resources(&mut giver, &mut receiver, 4.0).unwrap();

        assert_eq!(moved, 4.0);
        assert_eq!(giver.carried_resources(), 6.0);
        assert_eq!(receiver.carried_resources(), 4.0);
    }

    #[test]
    fn transfer_never_fabricates_resources_beyond_what_the_giver_actually_has() {
        let mut giver = founder_with_resources(3.0);
        let mut receiver = BiologicalState::founder(Sex::Male);

        let moved = transfer_resources(&mut giver, &mut receiver, 100.0).unwrap();

        assert_eq!(moved, 3.0, "can't transfer more than the giver has");
        assert_eq!(giver.carried_resources(), 0.0);
        assert_eq!(receiver.carried_resources(), 3.0);
    }

    #[test]
    fn total_resources_are_conserved_across_a_transfer() {
        let mut giver = founder_with_resources(7.0);
        let mut receiver = founder_with_resources(2.0);
        let total_before = giver.carried_resources() + receiver.carried_resources();

        transfer_resources(&mut giver, &mut receiver, 5.0).unwrap();

        let total_after = giver.carried_resources() + receiver.carried_resources();
        assert_eq!(total_before, total_after);
    }

    #[test]
    fn a_negative_transfer_amount_is_rejected_not_silently_reversed() {
        let mut giver = founder_with_resources(5.0);
        let mut receiver = BiologicalState::founder(Sex::Male);

        let result = transfer_resources(&mut giver, &mut receiver, -1.0);

        assert_eq!(result, Err(TransferError::NegativeAmount));
        assert_eq!(giver.carried_resources(), 5.0);
        assert_eq!(receiver.carried_resources(), 0.0);
    }

    #[test]
    fn a_dead_giver_cannot_transfer_and_neither_side_changes() {
        let mut giver = founder_with_resources(5.0);
        giver.adjust_health(-1.0).unwrap();
        assert!(!giver.is_alive());
        let mut receiver = BiologicalState::founder(Sex::Male);

        let result = transfer_resources(&mut giver, &mut receiver, 2.0);

        assert_eq!(result, Err(TransferError::GiverDead));
        assert_eq!(giver.carried_resources(), 5.0);
        assert_eq!(receiver.carried_resources(), 0.0);
    }

    #[test]
    fn a_dead_receiver_cannot_receive_and_neither_side_changes() {
        let mut giver = founder_with_resources(5.0);
        let mut receiver = BiologicalState::founder(Sex::Male);
        receiver.adjust_health(-1.0).unwrap();
        assert!(!receiver.is_alive());

        let result = transfer_resources(&mut giver, &mut receiver, 2.0);

        assert_eq!(result, Err(TransferError::ReceiverDead));
        assert_eq!(giver.carried_resources(), 5.0);
    }

    #[test]
    fn inflicting_injury_reduces_health_by_exactly_the_given_amount() {
        let mut victim = BiologicalState::founder(Sex::Female);
        inflict_injury(&mut victim, 0.3).unwrap();
        assert!((victim.health() - 0.7).abs() < 1e-6);
    }

    #[test]
    fn injury_respects_biologys_own_zero_floor_and_death_trigger() {
        let mut victim = BiologicalState::founder(Sex::Female);
        inflict_injury(&mut victim, 100.0).unwrap();
        assert_eq!(victim.health(), 0.0);
        assert!(!victim.is_alive());
    }

    #[test]
    fn a_negative_injury_amount_is_rejected_not_treated_as_healing() {
        let mut victim = BiologicalState::founder(Sex::Female);
        let result = inflict_injury(&mut victim, -0.5);
        assert_eq!(result, Err(InjuryError::NegativeAmount));
        assert_eq!(victim.health(), 1.0);
    }

    #[test]
    fn injuring_an_already_dead_individual_is_rejected_not_a_panic() {
        let mut victim = BiologicalState::founder(Sex::Female);
        inflict_injury(&mut victim, 1.0).unwrap();
        assert!(!victim.is_alive());

        let result = inflict_injury(&mut victim, 0.1);
        assert_eq!(result, Err(InjuryError::VictimAlreadyDead));
    }
}
