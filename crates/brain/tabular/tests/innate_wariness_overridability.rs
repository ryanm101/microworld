//! Proves `brain_api::apply_innate_wariness`'s veto formula never
//! changes over time, yet the *observed* approach rate measurably
//! rises once a real `TabularBrain` has learned that approaching pays
//! off — the overridability requirement from
//! `docs/mechanics/innate-wariness.md`, demonstrated against a real
//! brain rather than asserted in isolation.

use brain_api::{
    action_index, apply_innate_wariness, Brain, Experience, InnateWarinessConfig, Xorshift64Rng,
};
use brain_tabular::{TabularBrain, TabularConfig};
use motor::{ActionIntent, ActionKind, Direction};
use senses::Observation;

fn fixed_observation() -> Observation {
    Observation::new([0.0; 8], [0.5; 28], [0.0; 16], [0.0; 8], [0.0; 4])
}

/// Runs `trials` decide()+wariness-veto cycles against the same brain
/// and the same fixed observation, with a stimulus located East,
/// returning the fraction of final actions that actually end up being
/// `Move(East)` (i.e. survived both the brain's own policy and the
/// innate veto). East is used deliberately rather than North:
/// `ALL_ACTIONS[0]` is `Move(North)`, which an untrained Q-table's
/// tie-breaking defaults to — using it as the "approach" direction
/// would make the untrained baseline already near-ceiling and hide
/// the effect this test exists to prove.
fn observed_approach_rate(brain: &mut TabularBrain, trials: u64, seed_base: u64) -> f32 {
    let config = InnateWarinessConfig::default();
    let stimulus_east = (1.0, 0.0);
    let observation = fixed_observation();
    let mut approached = 0u64;
    for i in 0..trials {
        let proposed = brain.decide(&observation);
        let mut rng = Xorshift64Rng::new(seed_base + i);
        let result = apply_innate_wariness(proposed, stimulus_east, 1.0, 0.0, &config, &mut rng);
        if result.kind == ActionKind::Move(Direction::East) {
            approached += 1;
        }
    }
    approached as f32 / trials as f32
}

#[test]
fn a_brain_that_learns_approaching_pays_off_shows_rising_observed_approach_despite_a_fixed_veto_rate(
) {
    let observation = fixed_observation();
    let move_east = ActionIntent {
        kind: ActionKind::Move(Direction::East),
    };

    // Low exploration rate: high exploitation once learned, so the
    // trained Q-value actually drives decide(), not residual
    // randomness.
    let config = TabularConfig {
        exploration_rate: 0.02,
        ..TabularConfig::default()
    };
    let mut brain = TabularBrain::new(1, config);

    let baseline = observed_approach_rate(&mut brain, 500, 10_000);

    // Train heavily: repeatedly experience that Move(East) from this
    // exact state yields a strongly positive reward, so its Q-value
    // comes to dominate every other action's for this state.
    for _ in 0..500 {
        brain.learn(&Experience {
            observation,
            action: move_east,
            reward: 5.0,
            next_observation: observation,
            next_action: Some(move_east),
            terminal: false,
        });
    }

    let after_learning = observed_approach_rate(&mut brain, 500, 20_000);

    assert!(
        after_learning > baseline + 0.2,
        "expected learning to raise the observed approach rate despite an unchanged veto formula: baseline={baseline}, after_learning={after_learning}"
    );

    // Sanity: the brain itself is now proposing Move(East) far more
    // often (not just "got lucky with the veto roll") — confirms the
    // effect is really coming from the brain's policy, not noise in
    // the veto's RNG draws.
    let mut propose_east = 0u64;
    for _ in 0..200 {
        if brain.decide(&observation).kind == ActionKind::Move(Direction::East) {
            propose_east += 1;
        }
    }
    assert!(
        propose_east > 150,
        "expected the trained brain to propose Move(East) in the great majority of decide() calls, got {propose_east}/200"
    );
    let _ = action_index(move_east.kind);
}
