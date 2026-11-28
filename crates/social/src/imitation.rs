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
/// it in a context resembling `context`. Treated as a terminal,
/// standalone pseudo-episode (consistent with this project's existing
/// terminal-state convention: future value is zero, per
/// SPEC-survival-learning.md §21.2) — imitation contributes one data
/// point to the observer's learning, not a multi-step trajectory it
/// didn't actually live through.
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
        terminal: true,
    };
    observer.learn(&pseudo_experience);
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
}
