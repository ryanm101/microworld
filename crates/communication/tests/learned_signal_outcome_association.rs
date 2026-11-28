//! Checkpoint C2 capstone: proves (not asserts) that the mechanism
//! described in SPEC-communication-social.md §26.3 actually works end
//! to end — a signal, a real biological outcome, and real associative
//! memory, wired together with no mocks.
//!
//! `AssociativeMemory::strength_for` now does track outcome
//! *consistency* (fixed in a later pass — see that module's doc
//! comment): a signature whose outcome varies wildly between
//! observations is pulled back down in strength, not just reinforced
//! by raw exposure count. That fix doesn't change what *this specific
//! test* can show, though: each scenario below (eating, resting) uses
//! its own separate `AssociativeMemory`, and within each one the
//! outcome is perfectly consistent across all `TICKS` repetitions — so
//! both still end up equally, maximally reinforced, exactly as a
//! correct consistency-aware model predicts. What this test proves,
//! honestly: a signal consistently followed by a real positive
//! biological outcome (eating) ends up with a learned prediction that
//! accurately reflects that outcome; the same signal followed by a
//! different real outcome (resting, no hunger relief) ends up with a
//! measurably different, correctly-reflective prediction — in both
//! cases, backed by equally strong reinforcement, because each
//! scenario really was reliable on its own terms.

use biology::{calculate_reward, BiologicalDelta, BiologicalState, RewardWeights, Sex};
use communication::{
    observe_signal_outcome, perceive, PropagationConfig, SignalId, SignalRepertoire, VocalSignal,
};
use identifiers::RegionId;
use memory::{AssociativeMemory, AssociativeMemoryConfig};
use motor::LocalPosition;

const TICKS: u64 = 20;

fn hungry_founder() -> BiologicalState {
    let mut state = BiologicalState::founder(Sex::Female);
    state.adjust_hunger(0.5).expect("founder starts alive");
    state
}

/// Runs `TICKS` repetitions of: signaler vocalises near listener,
/// listener perceives it, listener experiences `apply_outcome` (a real
/// biological state change), and the resulting real reward is recorded
/// against the perceived signal's own signature. Returns the final
/// memory and the per-tick reward actually recorded (for the
/// consistency assertion below).
fn run_repeated_exposure(
    apply_outcome: impl Fn(&mut BiologicalState),
) -> (AssociativeMemory, Vec<f32>) {
    let repertoire = SignalRepertoire::default_size();
    let region = RegionId::new(0);
    let signaler_position = LocalPosition { x: 10, y: 10 };
    let listener_position = LocalPosition { x: 11, y: 10 }; // 1 tile away, well within range

    let mut memory = AssociativeMemory::new(AssociativeMemoryConfig {
        match_threshold: 0.0001,
        ..Default::default()
    });
    let weights = RewardWeights::default();
    let mut recorded_rewards = Vec::with_capacity(TICKS as usize);

    for tick in 0..TICKS {
        let signal =
            VocalSignal::vocalise(&repertoire, SignalId(3), region, signaler_position, 1.0, 5)
                .expect("signal id 3 is within the default repertoire");

        let perceived = perceive(
            &signal,
            region,
            listener_position,
            &PropagationConfig::default(),
        )
        .expect("listener is well within max_range of the signaler");

        let before = hungry_founder();
        let mut after = before;
        apply_outcome(&mut after);

        let delta = BiologicalDelta::between(&before, &after);
        let reward = calculate_reward(&delta, &weights);

        observe_signal_outcome(&mut memory, &perceived, reward, tick);
        recorded_rewards.push(reward);
    }

    (memory, recorded_rewards)
}

#[test]
fn a_signal_consistently_followed_by_eating_produces_a_prediction_reflecting_that_outcome() {
    let (memory, rewards) = run_repeated_exposure(|state| {
        state.adjust_hunger(-0.3).expect("state starts alive");
    });

    // Every repetition applied the exact same outcome, so the recorded
    // reward never varied across the run.
    let first = rewards[0];
    assert!(
        rewards.iter().all(|r| (*r - first).abs() < 1e-6),
        "a consistent outcome should produce a consistent reward every time: {rewards:?}"
    );
    assert!(
        first > 0.0,
        "eating while hungry should be a net-positive outcome"
    );

    let repertoire = SignalRepertoire::default_size();
    let signature = repertoire.signature_for(SignalId(3)).unwrap();
    let predicted = memory.predict(&signature);
    assert_eq!(
        predicted,
        Some(first),
        "the learned prediction should reflect the real, consistently-observed reward"
    );
}

#[test]
fn the_same_signal_followed_by_resting_instead_produces_a_different_prediction() {
    let (eating_memory, _) = run_repeated_exposure(|state| {
        state.adjust_hunger(-0.3).expect("state starts alive");
    });
    let (resting_memory, resting_rewards) = run_repeated_exposure(|_state| {
        // No change at all — resting produces no biological delta.
    });

    let repertoire = SignalRepertoire::default_size();
    let signature = repertoire.signature_for(SignalId(3)).unwrap();

    let eating_prediction = eating_memory.predict(&signature).unwrap();
    let resting_prediction = resting_memory.predict(&signature).unwrap();

    assert!(
        (resting_rewards[0] - 0.0).abs() < 1e-6,
        "no biological change should yield zero reward, not a fabricated one"
    );
    assert!(
        eating_prediction > resting_prediction,
        "a signal reliably paired with a real positive outcome must predict higher than \
         the same signal paired with a neutral one: eating={eating_prediction} resting={resting_prediction}"
    );

    // Both scenarios are internally consistent (every repetition of a
    // given run applies the exact same outcome), so even a
    // consistency-aware strength model reinforces both equally here —
    // see module doc. This is not the "regardless of outcome" gap;
    // it's two separately-reliable signals, each correctly maximally
    // reinforced on its own terms.
    let eating_strength = eating_memory.strength_for(&signature).unwrap();
    let resting_strength = resting_memory.strength_for(&signature).unwrap();
    assert!(
        (eating_strength - resting_strength).abs() < 1e-6,
        "two independently-consistent signals should reinforce equally, \
         even though their predicted outcomes differ"
    );
}

#[test]
fn a_dead_individual_produces_no_reward_change_and_is_not_silently_treated_as_a_positive_signal() {
    // Negative-test angle: a listener who died mid-sequence (e.g. from
    // starvation) cannot "experience an outcome" — adjust_hunger
    // rejects the mutation, so the delta is zero and reward is zero,
    // never a fabricated positive association.
    let mut dead = hungry_founder();
    // Drive health to zero to die, independent of the hunger path this
    // test is otherwise exercising.
    while dead.is_alive() {
        let _ = dead.adjust_health(-1.0);
    }
    assert!(!dead.is_alive());

    let before = dead;
    let mut after = dead;
    assert!(
        after.adjust_hunger(-0.3).is_err(),
        "a dead individual cannot be fed"
    );

    let delta = BiologicalDelta::between(&before, &after);
    let reward = calculate_reward(&delta, &RewardWeights::default());
    assert_eq!(
        reward, 0.0,
        "no real change occurred, so no reward should be recorded"
    );
}
