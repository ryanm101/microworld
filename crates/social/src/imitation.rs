//! Observational learning (SPEC-communication-social.md §27,
//! "individuals may learn through observation and imitation").
//!
//! An individual that observes another perform some action, followed
//! by a real outcome, can bias its own policy toward that action —
//! without having tried it itself yet. This is implemented as a
//! *pseudo-experience* fed through the observer's own `Brain::learn`,
//! reusing whatever learning rule the concrete brain architecture
//! already has, rather than reaching into its internals (a tabular
//! brain's Q-table, a linear/feed-forward brain's weights, etc. all
//! stay opaque to this module — it only ever talks to them through the
//! shared `Brain` trait).
//!
//! Scope limitation, not hidden: this demonstrates the mechanism using
//! any action already in `brain_api::ALL_ACTIONS` (proven here with
//! `Ingest`). `ActionKind::Vocalise` exists in `motor` but is not yet
//! in `ALL_ACTIONS` (a named follow-up from C2 — see
//! `tasks/todo-communication-social.md`), so imitating a vocalisation
//! specifically isn't exercised here; the mechanism is generic and
//! will work for it unchanged once that follow-up lands.

use brain_api::{Brain, Experience};
use motor::ActionIntent;
use senses::Observation;

/// Bias `observer`'s policy toward `observed_action`, given the real
/// `observed_reward` that followed when another individual performed
/// it in a context resembling `context`. Future value is zero for this
/// pseudo-experience, per SPEC-survival-learning.md §21.2 ("For
/// terminal states: Future action value = 0") — but this is achieved
/// via `next_action: None` (`brain_api::Experience`'s own documented
/// "ignored" case for a non-terminal transition with no known next
/// action — `brain_tabular::TabularBrain::learn` already matches `None
/// => 0.0` there regardless of `terminal`), NOT via `terminal: true`.
///
/// This is deliberately **not** a real episode boundary for `observer`:
/// imitating a demonstrator's one-off action is something the observer
/// does mid-episode, with its own life/episode continuing normally
/// afterward. `terminal: true` would be semantically dishonest here (it
/// means "the observer's episode just ended," which isn't true) and
/// has a real, costly side effect in any `Brain` that implements
/// eligibility traces: `TabularBrain::learn` wipes *every* live
/// SARSA(λ) trace on a terminal transition (`clear_traces`'s own doc
/// comment: "an episode boundary severs credit assignment") — which
/// would spuriously sever the observer's own in-progress multi-step
/// discovery chain every time it merely watched someone else act. See
/// `imitation_does_not_wipe_an_in_progress_eligibility_trace` below for
/// the regression this avoids, and
/// `crates/simulation-core/src/lib.rs`'s `apply_tick_imitation` doc
/// comment for the real, measured population-survival cost this used
/// to have before this function stopped claiming a terminal boundary
/// that was never really there.
pub fn imitate(
    observer: &mut dyn Brain,
    context: Observation,
    observed_action: ActionIntent,
    observed_reward: f32,
) {
    let pseudo_experience = Experience {
        observation: context,
        action: observed_action,
        reward: observed_reward,
        next_observation: context,
        next_action: None,
        terminal: false,
    };
    observer.learn(&pseudo_experience);
}

/// Bias `observer`'s policy toward an entire *observed trajectory* —
/// a demonstrator's whole successful multi-step chain (tool-assisted
/// hunting, vocalisation, fire-starting: this project's motivating
/// cases all require 3-4 sequential steps where only the last one
/// pays off), not just whichever single step the observer happened to
/// see last.
///
/// Each element is one observed `(context, observed_action,
/// observed_reward)` step, in the order the demonstrator actually
/// performed them. This feeds `observer.learn()` once per step, in
/// order, chaining each non-terminal step's `next_observation`/
/// `next_action` to the *next* step's `context`/`observed_action` —
/// mirroring exactly how a real on-policy trajectory chains a
/// `Pending` step to the following tick's `(observation, action)`
/// (see `checkpoint_b3_brain_loop.rs`'s `Pending`/`run_population`),
/// rather than inventing a different convention for a synthetic one.
/// The trajectory's *last* step has no real successor, so its
/// `next_action` is `None` — which `brain_tabular::TabularBrain::learn`
/// already treats as future value zero (per SPEC-survival-learning.md
/// §21.2) regardless of `terminal`. Every step, including the last, is
/// built with `terminal: false`: none of them are a real episode
/// boundary for the observer (see [`imitate`]'s doc comment for why
/// `terminal: true` would be both semantically dishonest and
/// destructive to a lambda>0 brain's eligibility traces) — only
/// `next_action`'s presence or absence distinguishes "a real successor
/// step exists" from "this is the last observed step," exactly as it
/// would be if the observer had lived through the sequence itself.
///
/// With a `Brain::learn` that implements eligibility traces (nonzero
/// lambda) — `brain_tabular::TabularBrain` with `TabularConfig.lambda
/// > 0.0` does, as of this writing — calling `learn()` once per step
/// in order lets that mechanism do the cross-step credit propagation
/// *within a single call to this function*
/// (`imitate_sequence_with_nonzero_lambda_strengthens_earlier_steps_in_a_single_pass`
/// proves it). This function doesn't need to (and deliberately
/// doesn't) reimplement any trace-like bookkeeping itself; it only has
/// to present the steps in the right order with the right
/// terminal/chaining shape, same as any other `Brain` consumer. At
/// `lambda == 0.0` (e.g. `TabularConfig::default()`), each step still
/// gets its own independent learning signal from its own reward and
/// from one-step SARSA bootstrapping off the next step's Q-value, but
/// a *single* pass over a trajectory with all-zero intermediate
/// rewards leaves those intermediate steps' Q-values unchanged — full
/// backward credit assignment at lambda=0 only emerges across
/// *repeated* observation of the same chain (see
/// `imitate_sequence_strengthens_earlier_zero_reward_steps_in_a_multi_step_chain`).
///
/// A length-1 `trajectory` is exactly equivalent to calling [`imitate`]
/// once with that one step (proven by
/// `imitate_sequence_of_one_step_matches_imitate`): its single step is
/// simultaneously the first and last, so it's built as a non-terminal
/// experience with `next_observation` equal to its own `context` and
/// `next_action: None` — the same shape `imitate` builds by hand.
pub fn imitate_sequence(observer: &mut dyn Brain, trajectory: &[(Observation, ActionIntent, f32)]) {
    for (index, (context, observed_action, observed_reward)) in trajectory.iter().enumerate() {
        let is_last_step = index + 1 == trajectory.len();
        let experience = if is_last_step {
            Experience {
                observation: *context,
                action: *observed_action,
                reward: *observed_reward,
                next_observation: *context,
                next_action: None,
                terminal: false,
            }
        } else {
            let (next_context, next_action, _next_reward) = trajectory[index + 1];
            Experience {
                observation: *context,
                action: *observed_action,
                reward: *observed_reward,
                next_observation: next_context,
                next_action: Some(next_action),
                terminal: false,
            }
        };
        observer.learn(&experience);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brain_tabular::{TabularBrain, TabularConfig};
    use motor::ActionKind;

    #[test]
    fn imitating_a_rewarding_action_measurably_increases_its_learned_value() {
        let mut observer = TabularBrain::new(42, TabularConfig::default());
        let context = Observation::zeroed();
        let ingest = ActionIntent {
            kind: ActionKind::Ingest,
        };

        let before = observer.q_value(&context, ingest.kind);
        imitate(&mut observer, context, ingest, 1.0);
        let after = observer.q_value(&context, ingest.kind);

        assert!(
            after > before,
            "imitating a positively-rewarded action should increase its learned value: before={before}, after={after}"
        );
    }

    #[test]
    fn imitating_a_punishing_action_does_not_increase_its_learned_value() {
        let mut observer = TabularBrain::new(42, TabularConfig::default());
        let context = Observation::zeroed();
        let rest = ActionIntent {
            kind: ActionKind::Rest,
        };

        let before = observer.q_value(&context, rest.kind);
        imitate(&mut observer, context, rest, -1.0);
        let after = observer.q_value(&context, rest.kind);

        assert!(
            after < before,
            "imitating a negatively-rewarded action should not increase its learned value: before={before}, after={after}"
        );
    }

    #[test]
    fn imitation_does_not_affect_the_learned_value_of_a_different_action() {
        let mut observer = TabularBrain::new(42, TabularConfig::default());
        let context = Observation::zeroed();
        let ingest = ActionIntent {
            kind: ActionKind::Ingest,
        };
        let unrelated = ActionKind::NoOp;

        let before = observer.q_value(&context, unrelated);
        imitate(&mut observer, context, ingest, 1.0);
        let after = observer.q_value(&context, unrelated);

        assert_eq!(
            before, after,
            "imitating one action must not change a different action's learned value"
        );
    }

    #[test]
    fn imitate_sequence_of_one_step_matches_imitate() {
        // Backward-compat/equivalence proof: a length-1 trajectory must
        // produce byte-for-byte identical learning to the existing
        // single-step `imitate`, since both end up building the exact
        // same terminal `Experience`.
        let context = Observation::zeroed();
        let ingest = ActionIntent {
            kind: ActionKind::Ingest,
        };

        let mut via_imitate = TabularBrain::new(42, TabularConfig::default());
        imitate(&mut via_imitate, context, ingest, 1.0);

        let mut via_sequence = TabularBrain::new(42, TabularConfig::default());
        imitate_sequence(&mut via_sequence, &[(context, ingest, 1.0)]);

        assert_eq!(
            via_imitate.q_value(&context, ingest.kind),
            via_sequence.q_value(&context, ingest.kind),
            "imitate_sequence of a single-element trajectory must learn identically to imitate"
        );
        assert_eq!(
            via_imitate.snapshot().payload,
            via_sequence.snapshot().payload,
            "the two brains' entire learned state must match exactly, not just one Q-value"
        );
    }

    /// A distinct `Observation` for each step of a synthetic chain —
    /// only `internal[0]` differs, which is enough for `TabularBrain`'s
    /// discretisation to key each step to its own distinct state.
    fn context_with(marker: f32) -> Observation {
        let mut internal = [0.0; senses::INTERNAL_LEN];
        internal[0] = marker;
        Observation::new(
            internal,
            [0.0; senses::VISUAL_LEN],
            [0.0; senses::AUDITORY_LEN],
            [0.0; senses::TACTILE_LEN],
            [0.0; senses::SMELL_LEN],
        )
    }

    #[test]
    fn imitate_sequence_strengthens_earlier_zero_reward_steps_in_a_multi_step_chain() {
        // The motivating case: a demonstrator completes a whole
        // successful multi-step chain (tool-assisted hunting,
        // vocalisation, fire-starting all need 3-4 sequential steps
        // where only the last one pays off) and the observer watches
        // the *entire* trajectory, not just whichever step it happened
        // to see last.
        //
        // Dependency check performed before writing this test:
        // `brain-tabular` had NOT yet gained eligibility-trace support
        // at the time this test was first written (no `lambda` field
        // existed on `TabularConfig`, and `cargo test -p brain-tabular`
        // showed no trace-related tests). It has since landed, mid-task,
        // in a concurrent change to that crate (see
        // `imitate_sequence_with_nonzero_lambda_strengthens_earlier_steps_in_a_single_pass`
        // below for the single-pass proof that unlocks) — this test is
        // kept as-is because it documents a real, still-supported case:
        // `TabularConfig::default()`'s `lambda` is `0.0`, so this is
        // exactly what an observer with default config actually gets.
        // What it proves, named honestly:
        //
        // A *single* forward pass over the trajectory does NOT move
        // the early zero-reward steps at all — each step's SARSA
        // bootstrap target reads the *next* step's Q-value as it
        // stood *before* that next step is itself learned this same
        // pass (steps are applied in chronological order, exactly like
        // a real on-policy tick loop, not reversed to fake instant
        // propagation), so on the first pass every next-value is still
        // 0 except the terminal step's own reward. This is the precise
        // gap eligibility traces (nonzero lambda) are meant to close
        // in a single pass — not yet available here.
        //
        // What standard TD backpropagation *does* give, honestly, is
        // propagation across *repeated* observation of the same
        // chain (multiple demonstrations, or one demonstrator
        // repeating it) — each repeat bootstraps off the *previous*
        // repeat's now-updated Q-values, so credit walks backward one
        // step per repetition. That's exactly what's proven below:
        // after enough repeated calls to `imitate_sequence` with the
        // same trajectory, every earlier step's Q-value has measurably
        // moved off its initial zero — real cross-step credit
        // propagation, just slower than a lambda>0 single pass would
        // give.
        let mut observer = TabularBrain::new(7, TabularConfig::default());

        let step_1_context = context_with(0.0);
        let step_2_context = context_with(0.1);
        let step_3_context = context_with(0.2);
        let step_4_context = context_with(0.3);

        let grasp = ActionIntent {
            kind: ActionKind::Grasp,
        };
        let manipulate = ActionIntent {
            kind: ActionKind::Manipulate,
        };
        let strike = ActionIntent {
            kind: ActionKind::Strike(motor::Direction::North),
        };
        let ingest = ActionIntent {
            kind: ActionKind::Ingest,
        };

        // A 4-step chain: grasp tool -> manipulate it into position ->
        // strike with it -> ingest the payoff. Only the last step
        // carries a real reward; the first three are zero-reward
        // intermediate steps, exactly like real tool-assisted hunting.
        let trajectory = [
            (step_1_context, grasp, 0.0),
            (step_2_context, manipulate, 0.0),
            (step_3_context, strike, 0.0),
            (step_4_context, ingest, 1.0),
        ];

        let before_step_1 = observer.q_value(&step_1_context, grasp.kind);
        let before_step_2 = observer.q_value(&step_2_context, manipulate.kind);
        let before_step_3 = observer.q_value(&step_3_context, strike.kind);
        assert_eq!(before_step_1, 0.0);
        assert_eq!(before_step_2, 0.0);
        assert_eq!(before_step_3, 0.0);

        // Repeated observation of the same successful chain — e.g. the
        // demonstrator (or several demonstrators) performing it
        // several times, each time fully observed.
        for _ in 0..10 {
            imitate_sequence(&mut observer, &trajectory);
        }

        let after_step_1 = observer.q_value(&step_1_context, grasp.kind);
        let after_step_2 = observer.q_value(&step_2_context, manipulate.kind);
        let after_step_3 = observer.q_value(&step_3_context, strike.kind);

        assert!(
            after_step_3 > before_step_3,
            "the step immediately preceding the rewarded step must pick up a nonzero signal \
             from bootstrapping off the rewarded step's Q-value: before={before_step_3}, after={after_step_3}"
        );
        assert!(
            after_step_2 > before_step_2,
            "an earlier zero-reward step must still get a nonzero learning signal once credit \
             has walked back to it across repeated observation: before={before_step_2}, after={after_step_2}"
        );
        assert!(
            after_step_1 > before_step_1,
            "the first step of the chain must still get a nonzero learning signal once credit \
             has walked all the way back to it: before={before_step_1}, after={after_step_1}"
        );
    }

    #[test]
    fn imitate_sequence_with_nonzero_lambda_strengthens_earlier_steps_in_a_single_pass() {
        // `brain-tabular` gained SARSA(λ) eligibility-trace support
        // partway through this task (confirmed via `cargo test -p
        // brain-tabular`, which now passes
        // `lambda_zero_reproduces_one_step_sarsa_bit_for_bit` and
        // `lambda_greater_than_zero_strengthens_earlier_steps_of_a_chain_in_one_learning_pass`)
        // — this is the "full effect" proof the lambda=0 test above
        // couldn't give: with a nonzero lambda, `learn()`'s own trace
        // mechanism broadcasts the terminal step's TD error backward to
        // every earlier step's trace *within one call*, so a single
        // `imitate_sequence` call over the whole trajectory is now
        // enough — exactly the "one full chain, one data point"
        // semantics this task set out to add, with no repetition
        // needed. `imitate_sequence` itself required no change to get
        // this: it was already just calling `observer.learn()` once per
        // step in order, so whatever cross-step credit propagation the
        // underlying `Brain` implements falls out automatically.
        let config = TabularConfig {
            lambda: 0.9,
            ..TabularConfig::default()
        };
        let mut observer = TabularBrain::new(7, config);

        let step_1_context = context_with(0.0);
        let step_2_context = context_with(0.1);
        let step_3_context = context_with(0.2);
        let step_4_context = context_with(0.3);

        let grasp = ActionIntent {
            kind: ActionKind::Grasp,
        };
        let manipulate = ActionIntent {
            kind: ActionKind::Manipulate,
        };
        let strike = ActionIntent {
            kind: ActionKind::Strike(motor::Direction::North),
        };
        let ingest = ActionIntent {
            kind: ActionKind::Ingest,
        };

        let trajectory = [
            (step_1_context, grasp, 0.0),
            (step_2_context, manipulate, 0.0),
            (step_3_context, strike, 0.0),
            (step_4_context, ingest, 1.0),
        ];

        let before_step_1 = observer.q_value(&step_1_context, grasp.kind);
        let before_step_2 = observer.q_value(&step_2_context, manipulate.kind);
        let before_step_3 = observer.q_value(&step_3_context, strike.kind);
        assert_eq!(before_step_1, 0.0);
        assert_eq!(before_step_2, 0.0);
        assert_eq!(before_step_3, 0.0);

        // A SINGLE observation of the whole chain — no repetition.
        imitate_sequence(&mut observer, &trajectory);

        let after_step_1 = observer.q_value(&step_1_context, grasp.kind);
        let after_step_2 = observer.q_value(&step_2_context, manipulate.kind);
        let after_step_3 = observer.q_value(&step_3_context, strike.kind);

        assert!(
            after_step_3 > before_step_3,
            "with lambda>0, a single pass must already strengthen the step just before the \
             reward: before={before_step_3}, after={after_step_3}"
        );
        assert!(
            after_step_2 > before_step_2,
            "with lambda>0, a single pass must already strengthen an earlier zero-reward step \
             via eligibility traces: before={before_step_2}, after={after_step_2}"
        );
        assert!(
            after_step_1 > before_step_1,
            "with lambda>0, a single pass must already strengthen the first step of the chain \
             via eligibility traces: before={before_step_1}, after={after_step_1}"
        );
    }

    #[test]
    fn imitation_does_not_wipe_an_in_progress_eligibility_trace() {
        // The exact regression this fix closes. Before the fix,
        // `imitate`'s pseudo-experience was `terminal: true`, and
        // `TabularBrain::learn` wipes *every* live SARSA(λ) trace on
        // any terminal transition — so a real observer mid-chain who
        // merely watched a nearby demonstrator act would have its own
        // in-progress credit-assignment chain severed as a side effect,
        // for no reason connected to anything it itself did.
        //
        // This builds a real 2-step on-policy chain (obs1 -> obs2,
        // same action, zero intermediate reward, final real reward)
        // with one `imitate` call for an unrelated action/context
        // spliced in between the two real steps — exactly the
        // interleaving a live tick loop produces (an individual's own
        // on-policy step, then a passive observation of someone else,
        // then its own next on-policy step). Hand-computed expected
        // values below prove the first step's trace is still alive
        // (and gets credited by the final real reward) *despite* the
        // imitation event in between — before this fix, that trace
        // would have been wiped to exactly 0.0 by the imitation call's
        // own (previously terminal) side effect, and `q(obs1, chain_action)`
        // would have stayed exactly 0.0 forever (its own real reward was
        // 0.0, so nothing else could have moved it off zero).
        let config = TabularConfig {
            learning_rate: 0.5,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            buckets_per_dimension: 5,
            max_q_table_entries: 100,
            lambda: 0.9,
            max_trace_entries: 50,
        };
        let mut observer = TabularBrain::new(1, config);

        let obs1 = context_with(0.0);
        let obs2 = context_with(0.1);
        let unrelated_context = context_with(5.0);
        let chain_action = ActionIntent {
            kind: ActionKind::Grasp,
        };
        let unrelated_action = ActionIntent {
            kind: ActionKind::Ingest,
        };

        // Real step 1 of the observer's own on-policy chain: zero
        // reward, non-terminal, chaining to step 2.
        observer.learn(&Experience {
            observation: obs1,
            action: chain_action,
            reward: 0.0,
            next_observation: obs2,
            next_action: Some(chain_action),
            terminal: false,
        });
        assert_eq!(observer.q_value(&obs1, chain_action.kind), 0.0);

        // A passive imitation event, mid-chain — the observer watched
        // an unrelated nearby demonstrator perform an unrelated action
        // with a real reward, with its own real chain still in
        // progress (step 1 done, step 2 not yet taken).
        imitate(&mut observer, unrelated_context, unrelated_action, 1.0);

        // Real step 2 of the observer's own on-policy chain: the real
        // terminal reward that should reach backward into step 1's
        // trace, if (and only if) that trace actually survived the
        // imitation event spliced in between.
        observer.learn(&Experience {
            observation: obs2,
            action: chain_action,
            reward: 100.0,
            next_observation: obs2,
            next_action: None,
            terminal: true,
        });

        let q_obs1 = observer.q_value(&obs1, chain_action.kind);
        assert!(
            q_obs1 > 0.0,
            "obs1's trace must have survived the interleaved imitation event to be credited \
             by the final real reward: got q(obs1, chain_action)={q_obs1}"
        );

        // Hand-computed exact expected values (decay = discount_factor
        // * lambda = 0.81 throughout):
        // step 1: td_error=0, so q(obs1) stays 0.0; trace(obs1) decays
        //   1.0 -> 0.81.
        // imitate: td_error=1.0+0.9*0-0=1.0; q(obs1) += 0.5*1.0*0.81 =
        //   0.405 (broadcast from the shared TD error, the same
        //   mechanism that lets a chain's earlier steps pick up credit
        //   at all); trace(obs1) decays 0.81 -> 0.6561.
        // step 2 (terminal): td_error=100.0+0.9*0-0=100.0; q(obs1) +=
        //   0.5*100.0*0.6561 = 32.805, for a final total of 33.21.
        let expected_q_obs1 = 33.21_f32;
        let epsilon = 1e-2;
        assert!(
            (q_obs1 - expected_q_obs1).abs() < epsilon,
            "q(obs1, chain_action)={q_obs1}, expected {expected_q_obs1}"
        );
    }
}
