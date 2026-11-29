//! The random-action control brain: the experimental baseline every
//! learning architecture must be compared against
//! (SPEC-survival-learning.md §21.2, Success Criterion 5). It never
//! learns — `learn()` is a deliberate no-op — and proposes a uniformly
//! random legal-shaped action every tick. "Legal-shaped" means drawn
//! from [`brain_api::ALL_ACTIONS`]; whether the world actually permits
//! it in the individual's current situation is for `motor` to decide,
//! not this brain.

use brain_api::{Brain, BrainArchitecture, BrainSnapshot, Experience};
use motor::ActionIntent;
use senses::Observation;

pub struct RandomBrain {
    rng: brain_api::Xorshift64Rng,
}

impl RandomBrain {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: brain_api::Xorshift64Rng::new(seed),
        }
    }
}

impl Brain for RandomBrain {
    fn decide(&mut self, _observation: &Observation) -> ActionIntent {
        let idx = self.rng.next_index(brain_api::ALL_ACTIONS.len());
        ActionIntent {
            kind: brain_api::ALL_ACTIONS[idx],
        }
    }

    /// A deliberate no-op: this brain is the control, not a learner.
    fn learn(&mut self, _experience: &Experience) {}

    fn snapshot(&self) -> BrainSnapshot {
        BrainSnapshot {
            architecture: BrainArchitecture::Random,
            payload: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn decide_only_ever_proposes_an_action_from_all_actions() {
        let mut brain = RandomBrain::new(1);
        let observation = Observation::zeroed();
        for _ in 0..500 {
            let intent = brain.decide(&observation);
            assert!(
                brain_api::ALL_ACTIONS.contains(&intent.kind),
                "{:?} is not in ALL_ACTIONS",
                intent.kind
            );
        }
    }

    #[test]
    fn decide_ignores_the_observation_entirely() {
        // Negative check on the "control" property: feeding it very
        // different observations must not change the *distribution* of
        // proposed actions in a way that would mean it's secretly
        // reading the input. Same seed, two different observations,
        // same resulting action sequence.
        let mut brain_a = RandomBrain::new(5);
        let mut brain_b = RandomBrain::new(5);
        let obs_a = Observation::zeroed();
        let mut internal = [0.0; senses::INTERNAL_LEN];
        internal[0] = 1.0;
        let obs_b = Observation::new(
            internal,
            [0.0; senses::VISUAL_LEN],
            [0.0; senses::AUDITORY_LEN],
            [0.0; senses::TACTILE_LEN],
            [0.0; senses::SMELL_LEN],
        );
        for _ in 0..50 {
            assert_eq!(brain_a.decide(&obs_a).kind, brain_b.decide(&obs_b).kind);
        }
    }

    #[test]
    fn decide_produces_more_than_one_distinct_action_over_many_calls() {
        // Rules out the degenerate case of always returning the same
        // action — a "random" brain that isn't actually varying would
        // make for a meaningless control.
        let mut brain = RandomBrain::new(123);
        let observation = Observation::zeroed();
        // ActionKind doesn't implement Hash, so distinctness is judged
        // via each action's stable ALL_ACTIONS index instead.
        let seen: HashSet<usize> = (0..200)
            .map(|_| brain_api::action_index(brain.decide(&observation).kind))
            .collect();
        assert!(
            seen.len() > 1,
            "expected varied actions across 200 draws, got only {} distinct index/indices",
            seen.len()
        );
    }

    #[test]
    fn different_seeds_produce_different_action_sequences() {
        let mut a = RandomBrain::new(1);
        let mut b = RandomBrain::new(2);
        let observation = Observation::zeroed();
        let seq_a: Vec<_> = (0..30).map(|_| a.decide(&observation).kind).collect();
        let seq_b: Vec<_> = (0..30).map(|_| b.decide(&observation).kind).collect();
        assert_ne!(seq_a, seq_b);
    }

    #[test]
    fn learn_is_a_genuine_no_op_decide_is_unaffected_by_prior_learn_calls() {
        let mut with_learn_calls = RandomBrain::new(7);
        let mut without_learn_calls = RandomBrain::new(7);
        let observation = Observation::zeroed();

        let fabricated_experience = Experience {
            observation,
            action: ActionIntent {
                kind: brain_api::ALL_ACTIONS[0],
            },
            reward: 999.0,
            next_observation: observation,
            next_action: None,
            terminal: true,
        };
        for _ in 0..10 {
            with_learn_calls.learn(&fabricated_experience);
        }

        for _ in 0..30 {
            assert_eq!(
                with_learn_calls.decide(&observation).kind,
                without_learn_calls.decide(&observation).kind
            );
        }
    }

    #[test]
    fn snapshot_reports_the_random_architecture_with_an_empty_payload() {
        let brain = RandomBrain::new(1);
        let snapshot = brain.snapshot();
        assert_eq!(snapshot.architecture, BrainArchitecture::Random);
        assert!(snapshot.payload.is_empty());
    }

    #[test]
    fn works_through_a_boxed_dyn_brain_trait_object() {
        // Confirms RandomBrain is usable exactly the way a tick loop or
        // checkpoint path would use any Brain — through the trait, not
        // its concrete type.
        let mut brain: Box<dyn Brain> = Box::new(RandomBrain::new(1));
        let observation = Observation::zeroed();
        let intent = brain.decide(&observation);
        assert!(brain_api::ALL_ACTIONS.contains(&intent.kind));
    }
}
