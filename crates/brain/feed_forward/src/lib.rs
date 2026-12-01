//! Multilayer feed-forward brain: one hidden layer with `tanh`
//! activation, trained by single-step on-policy backprop (SARSA-style
//! TD error backpropagated through the output and hidden layers).
//! SPEC-cognitive-evolution.md §21.5 lists this as the step beyond
//! linear approximation — it can represent non-linear relationships
//! between observation dimensions that a linear brain cannot.
//!
//! See `docs/mechanics/brain-feed-forward.md` for the formula and tuning.

use brain_api::{action_index, ALL_ACTIONS};
use motor::ActionIntent;
use senses::{Observation, TOTAL_LEN};

/// Tunable knobs for [`FeedForwardBrain`]. See
/// `docs/mechanics/brain-feed-forward.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedForwardConfig {
    /// Gradient step size for the backprop update.
    pub learning_rate: f32,
    /// SARSA's gamma.
    pub discount_factor: f32,
    /// Probability of taking a uniformly random action instead of the
    /// current best-known one, per `decide()` call.
    pub exploration_rate: f32,
    /// Initial weights are drawn uniformly from
    /// `[-weight_init_scale, weight_init_scale]`. Zero disables random
    /// init (all weights start at exactly zero).
    pub weight_init_scale: f32,
    /// Number of hidden neurons. SPEC §21.5 proposes 64 for the
    /// permanent world; smaller values are useful for testing/
    /// resource-constrained deployments.
    pub hidden_size: usize,
}

impl Default for FeedForwardConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.01,
            discount_factor: 0.9,
            exploration_rate: 0.1,
            weight_init_scale: 0.01,
            hidden_size: 64,
        }
    }
}

/// Returned by [`FeedForwardBrain::from_snapshot`] when the bytes
/// can't be restored into a working brain.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FromSnapshotError {
    #[error(
        "snapshot is tagged {found:?}, not FeedForward — wrong brain type for this restore path"
    )]
    WrongArchitecture { found: brain_api::BrainArchitecture },
    #[error("failed to decode snapshot payload: {message}")]
    Decode { message: String },
    #[error("payload has hidden_size {found}, but the provided config expects {expected}")]
    WrongHiddenSize { found: usize, expected: usize },
    #[error("payload has {found} output rows, expected {expected} (one per action)")]
    WrongActionCount { found: usize, expected: usize },
    #[error("a weight row has {found} entries, expected {expected}")]
    WrongRowLength { found: usize, expected: usize },
}

/// Checks every row in `rows` has exactly `expected` entries, used by
/// `from_snapshot` for both `w1` (against `TOTAL_LEN`) and `w2`
/// (against `config.hidden_size`) — the same shape check, just against
/// two different expected widths.
fn validate_row_lengths(rows: &[Vec<f32>], expected: usize) -> Result<(), FromSnapshotError> {
    for row in rows {
        if row.len() != expected {
            return Err(FromSnapshotError::WrongRowLength {
                found: row.len(),
                expected,
            });
        }
    }
    Ok(())
}

/// Checks `found` against the one architecture tag this crate restores
/// (`FeedForward`), shared by `from_snapshot` and `summarize` — both
/// need the identical check before touching the payload bytes.
fn check_architecture(found: brain_api::BrainArchitecture) -> Result<(), FromSnapshotError> {
    if found != brain_api::BrainArchitecture::FeedForward {
        return Err(FromSnapshotError::WrongArchitecture { found });
    }
    Ok(())
}

type SerializedPayload = (
    Vec<Vec<f32>>, // w1: [hidden_size][TOTAL_LEN]
    Vec<f32>,      // b1: [hidden_size]
    Vec<Vec<f32>>, // w2: [ALL_ACTIONS.len()][hidden_size]
    Vec<f32>,      // b2: [ALL_ACTIONS.len()]
);

/// Feed-forward brain. See the module docs and
/// `docs/mechanics/brain-feed-forward.md`.
pub struct FeedForwardBrain {
    config: FeedForwardConfig,
    rng: brain_api::Xorshift64Rng,
    /// Input-to-hidden weights, shape `[hidden_size][TOTAL_LEN]`.
    w1: Vec<Vec<f32>>,
    /// Hidden biases, shape `[hidden_size]`.
    b1: Vec<f32>,
    /// Hidden-to-output weights, shape `[ALL_ACTIONS.len()][hidden_size]`.
    w2: Vec<Vec<f32>>,
    /// Output biases, shape `[ALL_ACTIONS.len()]`. The output layer has
    /// no activation function — outputs are unbounded Q-value
    /// estimates, not squashed to `[-1, 1]`.
    b2: [f32; ALL_ACTIONS.len()],
}

impl FeedForwardBrain {
    pub fn new(seed: u64, config: FeedForwardConfig) -> Self {
        let mut rng = brain_api::Xorshift64Rng::new(seed);
        let init = |rng: &mut brain_api::Xorshift64Rng, scale: f32| {
            (rng.next_f32_unit() * 2.0 - 1.0) * scale
        };
        let w1 = (0..config.hidden_size)
            .map(|_| {
                (0..TOTAL_LEN)
                    .map(|_| init(&mut rng, config.weight_init_scale))
                    .collect()
            })
            .collect();
        let b1 = vec![0.0; config.hidden_size];
        let w2 = (0..ALL_ACTIONS.len())
            .map(|_| {
                (0..config.hidden_size)
                    .map(|_| init(&mut rng, config.weight_init_scale))
                    .collect()
            })
            .collect();
        Self {
            config,
            rng,
            w1,
            b1,
            w2,
            b2: [0.0; ALL_ACTIONS.len()],
        }
    }

    pub fn with_defaults(seed: u64) -> Self {
        Self::new(seed, FeedForwardConfig::default())
    }

    pub fn from_snapshot(
        snapshot: &brain_api::BrainSnapshot,
        seed: u64,
        config: FeedForwardConfig,
    ) -> Result<Self, FromSnapshotError> {
        check_architecture(snapshot.architecture)?;
        let (w1, b1, w2, b2): SerializedPayload =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        if w1.len() != config.hidden_size || b1.len() != config.hidden_size {
            return Err(FromSnapshotError::WrongHiddenSize {
                found: w1.len().max(b1.len()),
                expected: config.hidden_size,
            });
        }
        validate_row_lengths(&w1, TOTAL_LEN)?;
        if w2.len() != ALL_ACTIONS.len() || b2.len() != ALL_ACTIONS.len() {
            return Err(FromSnapshotError::WrongActionCount {
                found: w2.len().max(b2.len()),
                expected: ALL_ACTIONS.len(),
            });
        }
        validate_row_lengths(&w2, config.hidden_size)?;
        let mut b2_arr = [0.0; ALL_ACTIONS.len()];
        b2_arr.copy_from_slice(&b2);

        Ok(Self {
            config,
            rng: brain_api::Xorshift64Rng::new(seed),
            w1,
            b1,
            w2,
            b2: b2_arr,
        })
    }

    pub fn config(&self) -> &FeedForwardConfig {
        &self.config
    }

    /// Decode a [`brain_api::BrainSnapshot`] into a human-observable
    /// [`brain_api::CognitiveSummary`] without needing the original
    /// [`FeedForwardConfig`] — `hidden_size` is read directly from the
    /// payload's own vector lengths, not asserted against a caller-
    /// supplied config. Per-action stats summarize the *output layer*
    /// (`w2`) weight magnitude — the hidden layer (`w1`) isn't
    /// per-action, so it isn't represented per-action here.
    pub fn summarize(
        snapshot: &brain_api::BrainSnapshot,
    ) -> Result<brain_api::CognitiveSummary, FromSnapshotError> {
        check_architecture(snapshot.architecture)?;
        let (_w1, _b1, w2, _b2): SerializedPayload = postcard::from_bytes(&snapshot.payload)
            .map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let per_action = w2
            .iter()
            .enumerate()
            .map(|(action_index, row)| {
                let abs_values: Vec<f32> = row.iter().map(|w| w.abs()).collect();
                let count = abs_values.len().max(1) as f32;
                let sum: f32 = abs_values.iter().sum();
                brain_api::ActionValueStats {
                    action_index,
                    mean_abs: sum / count,
                    max_abs: abs_values.iter().cloned().fold(0.0, f32::max),
                    min_abs: abs_values.iter().cloned().fold(f32::MAX, f32::min),
                }
            })
            .collect();

        Ok(brain_api::CognitiveSummary {
            architecture: brain_api::BrainArchitecture::FeedForward,
            learned_entries: None,
            per_action,
        })
    }

    /// Runs the forward pass, returning `(hidden, outputs)` so `learn`
    /// can backprop without redoing the forward pass.
    fn forward(&self, observation: &Observation) -> (Vec<f32>, [f32; ALL_ACTIONS.len()]) {
        let inputs: Vec<f32> = observation.all_values().collect();
        let hidden: Vec<f32> = self
            .w1
            .iter()
            .zip(self.b1.iter())
            .map(|(row, bias)| {
                let pre_activation: f32 = bias
                    + row
                        .iter()
                        .zip(inputs.iter())
                        .map(|(w, x)| w * x)
                        .sum::<f32>();
                pre_activation.tanh()
            })
            .collect();
        let mut outputs = [0.0; ALL_ACTIONS.len()];
        for (a, (row, bias)) in self.w2.iter().zip(self.b2.iter()).enumerate() {
            outputs[a] = bias
                + row
                    .iter()
                    .zip(hidden.iter())
                    .map(|(w, h)| w * h)
                    .sum::<f32>();
        }
        (hidden, outputs)
    }

    /// The approximated value for `(observation, action)`. Exposed for
    /// inspection/testing.
    pub fn q_value(&self, observation: &Observation, action: motor::ActionKind) -> f32 {
        let (_, outputs) = self.forward(observation);
        outputs[action_index(action)]
    }

    fn best_action_index(&self, outputs: &[f32; ALL_ACTIONS.len()]) -> usize {
        let mut best_index = 0;
        let mut best_value = outputs[0];
        for (index, &value) in outputs.iter().enumerate().skip(1) {
            if value > best_value {
                best_value = value;
                best_index = index;
            }
        }
        best_index
    }
}

impl brain_api::Brain for FeedForwardBrain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent {
        let roll = self.rng.next_f32_unit();
        let chosen_index = if roll < self.config.exploration_rate {
            self.rng.next_index(ALL_ACTIONS.len())
        } else {
            let (_, outputs) = self.forward(observation);
            self.best_action_index(&outputs)
        };
        ActionIntent {
            kind: ALL_ACTIONS[chosen_index],
        }
    }

    fn learn(&mut self, experience: &brain_api::Experience) {
        let action_idx = action_index(experience.action.kind);
        let (hidden, outputs) = self.forward(&experience.observation);
        let current_q = outputs[action_idx];

        // SPEC-survival-learning.md §21.2: terminal states have a
        // future action value of exactly zero.
        let next_value = if experience.terminal {
            0.0
        } else {
            match experience.next_action {
                Some(next_action) => self.q_value(&experience.next_observation, next_action.kind),
                None => 0.0,
            }
        };

        let td_error = experience.reward + self.config.discount_factor * next_value - current_q;
        let lr = self.config.learning_rate;

        // Output layer has no activation, so d(output)/d(pre-activation) = 1:
        // the gradient at the output is exactly td_error for the taken
        // action's row, and exactly zero for every other action's row
        // (only the taken action's Q-estimate was used to compute reward).
        let delta_output = lr * td_error;

        // Snapshot the pre-update w2 row for the taken action — the
        // hidden-layer gradient depends on these *old* weights, and
        // updating w2 first would otherwise corrupt that computation.
        let w2_row_before_update = self.w2[action_idx].clone();

        for (w, h) in self.w2[action_idx].iter_mut().zip(hidden.iter()) {
            *w += delta_output * h;
        }
        self.b2[action_idx] += delta_output;

        // Backprop through tanh: d(tanh(z))/dz = 1 - tanh(z)^2 = 1 - hidden^2.
        let inputs: Vec<f32> = experience.observation.all_values().collect();
        for j in 0..self.config.hidden_size {
            let delta_hidden =
                delta_output * w2_row_before_update[j] * (1.0 - hidden[j] * hidden[j]);
            for (w, x) in self.w1[j].iter_mut().zip(inputs.iter()) {
                *w += delta_hidden * x;
            }
            self.b1[j] += delta_hidden;
        }
    }

    fn snapshot(&self) -> brain_api::BrainSnapshot {
        let payload: SerializedPayload = (
            self.w1.clone(),
            self.b1.clone(),
            self.w2.clone(),
            self.b2.to_vec(),
        );
        let bytes = postcard::to_allocvec(&payload).expect("weights/biases always serialize");
        brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::FeedForward,
            payload: bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brain_api::{Brain, Experience};
    use motor::ActionKind;

    fn obs(value: f32) -> Observation {
        let internal = [value; senses::INTERNAL_LEN];
        let visual = [value; senses::VISUAL_LEN];
        let auditory = [value; senses::AUDITORY_LEN];
        let tactile = [value; senses::TACTILE_LEN];
        let smell = [value; senses::SMELL_LEN];
        Observation::new(internal, visual, auditory, tactile, smell)
    }

    fn zero_init_config(hidden_size: usize, learning_rate: f32) -> FeedForwardConfig {
        FeedForwardConfig {
            learning_rate,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            weight_init_scale: 0.0,
            hidden_size,
        }
    }

    #[test]
    fn decide_always_returns_a_legal_action_from_all_actions() {
        let mut brain = FeedForwardBrain::with_defaults(1);
        for i in 0..50 {
            let action = brain.decide(&obs((i as f32 / 50.0) * 2.0 - 1.0)).kind;
            assert!(ALL_ACTIONS.contains(&action));
        }
    }

    #[test]
    fn extreme_valid_observations_never_produce_nan_or_panic() {
        let mut brain = FeedForwardBrain::with_defaults(2);
        for extreme in [obs(-1.0), obs(1.0)] {
            let action = brain.decide(&extreme).kind;
            assert!(ALL_ACTIONS.contains(&action));
            for a in ALL_ACTIONS {
                let q = brain.q_value(&extreme, a);
                assert!(q.is_finite(), "q_value produced non-finite value: {q}");
            }
        }
    }

    #[test]
    fn learn_updates_only_bias_when_all_weights_start_at_zero() {
        // With every weight at zero, hidden = tanh(0) = 0 for every
        // neuron, so the hidden-to-output product is zero regardless
        // of w2's value, and the hidden-layer gradient (which depends
        // on w2's pre-update value) is also zero. Only the output
        // bias for the taken action moves. This makes the exact
        // post-update Q-value hand-computable.
        let config = zero_init_config(4, 0.5);
        let mut brain = FeedForwardBrain::new(3, config);
        let observation = obs(1.0);
        let action = ActionIntent {
            kind: ActionKind::Rest,
        };

        assert_eq!(brain.q_value(&observation, ActionKind::Rest), 0.0);

        brain.learn(&Experience {
            observation,
            action,
            reward: 10.0,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });

        // terminal=true => next_value = 0. td_error = 10 + 0 - 0 = 10.
        // delta_output = lr * td_error = 0.5 * 10 = 5.
        // b2[Rest] = 0 + 5 = 5. w2 unchanged (hidden was all zero).
        // hidden is still all zero after this update (w1/b1 unchanged),
        // so Q(s, Rest) = b2[Rest] + sum(w2 * hidden) = 5 + 0 = 5.
        let actual = brain.q_value(&observation, ActionKind::Rest);
        assert!((actual - 5.0).abs() < 1e-5, "expected 5.0, got {actual}");

        // Every other action's output must be completely unaffected.
        for other in ALL_ACTIONS {
            if other != ActionKind::Rest {
                assert_eq!(
                    brain.q_value(&observation, other),
                    0.0,
                    "action {other:?} should not have been touched"
                );
            }
        }
    }

    #[test]
    fn learn_moves_a_randomly_initialized_networks_q_value_closer_to_the_target() {
        let config = FeedForwardConfig {
            learning_rate: 0.001,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            weight_init_scale: 0.3,
            hidden_size: 8,
        };
        let mut brain = FeedForwardBrain::new(11, config);
        let observation = obs(0.4);
        let action = ActionIntent {
            kind: ActionKind::Ingest,
        };
        let target = 20.0;

        let before = brain.q_value(&observation, ActionKind::Ingest);
        brain.learn(&Experience {
            observation,
            action,
            reward: target,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });
        let after = brain.q_value(&observation, ActionKind::Ingest);

        assert!(
            (after - target).abs() < (before - target).abs(),
            "update did not move Q closer to the reward target: before={before}, after={after}, target={target}"
        );
    }

    #[test]
    fn terminal_experience_ignores_next_action_and_next_observation() {
        let config = zero_init_config(4, 1.0);
        let mut terminal_brain = FeedForwardBrain::new(5, config.clone());
        let mut nonterminal_brain = FeedForwardBrain::new(5, config);

        let observation = obs(0.5);
        let next_observation = obs(0.9); // deliberately different
        let action = ActionIntent {
            kind: ActionKind::Ingest,
        };

        // Pre-train Rest (the "next action") to a large value on both,
        // so a nonzero next_value is actually available to ignore/use.
        let pretrain = Experience {
            observation: next_observation,
            action: ActionIntent {
                kind: ActionKind::Rest,
            },
            reward: 100.0,
            next_observation,
            next_action: None,
            terminal: true,
        };
        terminal_brain.learn(&pretrain);
        nonterminal_brain.learn(&pretrain);

        let terminal_experience = Experience {
            observation,
            action,
            reward: 1.0,
            next_observation,
            next_action: Some(ActionIntent {
                kind: ActionKind::Rest,
            }),
            terminal: true,
        };
        let mut nonterminal_experience = terminal_experience.clone();
        nonterminal_experience.terminal = false;

        terminal_brain.learn(&terminal_experience);
        nonterminal_brain.learn(&nonterminal_experience);

        let terminal_q = terminal_brain.q_value(&observation, ActionKind::Ingest);
        let nonterminal_q = nonterminal_brain.q_value(&observation, ActionKind::Ingest);
        assert_ne!(
            terminal_q, nonterminal_q,
            "terminal=true must ignore the (now-valuable) next_action, unlike terminal=false"
        );
    }

    #[test]
    fn snapshot_round_trips_weights_and_biases_exactly() {
        let mut brain = FeedForwardBrain::with_defaults(6);
        for i in 0..5 {
            let o = obs((i as f32) / 5.0);
            brain.learn(&Experience {
                observation: o,
                action: ActionIntent {
                    kind: ActionKind::Ingest,
                },
                reward: i as f32,
                next_observation: o,
                next_action: None,
                terminal: true,
            });
        }

        let snapshot = brain.snapshot();
        assert_eq!(
            snapshot.architecture,
            brain_api::BrainArchitecture::FeedForward
        );

        let restored = FeedForwardBrain::from_snapshot(&snapshot, 99, FeedForwardConfig::default())
            .expect("valid snapshot must restore");

        for action in ALL_ACTIONS {
            for value in [-1.0, 0.0, 0.5, 1.0] {
                let o = obs(value);
                assert_eq!(
                    brain.q_value(&o, action),
                    restored.q_value(&o, action),
                    "mismatch for action {action:?} at observation value {value}"
                );
            }
        }
    }

    #[test]
    fn from_snapshot_rejects_wrong_architecture_tag() {
        let wrong = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Linear,
            payload: vec![],
        };
        let result = FeedForwardBrain::from_snapshot(&wrong, 1, FeedForwardConfig::default());
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongArchitecture {
                found: brain_api::BrainArchitecture::Linear
            })
        ));
    }

    #[test]
    fn from_snapshot_rejects_truncated_payload_bytes() {
        let truncated = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::FeedForward,
            payload: vec![1, 2, 3],
        };
        let result = FeedForwardBrain::from_snapshot(&truncated, 1, FeedForwardConfig::default());
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }

    #[test]
    fn from_snapshot_rejects_mismatched_hidden_size() {
        let mut brain = FeedForwardBrain::new(1, zero_init_config(4, 0.1));
        brain.learn(&Experience {
            observation: obs(0.5),
            action: ActionIntent {
                kind: ActionKind::Rest,
            },
            reward: 1.0,
            next_observation: obs(0.5),
            next_action: None,
            terminal: true,
        });
        let snapshot = brain.snapshot();

        // Restoring with a config expecting a *different* hidden_size
        // than what was serialized must fail loudly, not silently
        // reinterpret the bytes.
        let result = FeedForwardBrain::from_snapshot(&snapshot, 1, zero_init_config(8, 0.1));
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongHiddenSize {
                found: 4,
                expected: 8
            })
        ));
    }

    #[test]
    fn summarize_reports_real_output_layer_magnitudes_per_action() {
        let config = FeedForwardConfig {
            learning_rate: 0.001,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            weight_init_scale: 1.0,
            hidden_size: 8,
        };
        let brain = FeedForwardBrain::new(11, config);
        let snapshot = brain.snapshot();
        let summary = FeedForwardBrain::summarize(&snapshot).unwrap();

        assert_eq!(
            summary.architecture,
            brain_api::BrainArchitecture::FeedForward
        );
        assert_eq!(summary.learned_entries, None);
        assert_eq!(summary.per_action.len(), ALL_ACTIONS.len());
        assert!(summary.per_action.iter().any(|s| s.max_abs > 0.0));
    }

    #[test]
    fn summarize_rejects_wrong_architecture_tag() {
        let wrong = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![],
        };
        let result = FeedForwardBrain::summarize(&wrong);
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongArchitecture {
                found: brain_api::BrainArchitecture::Tabular
            })
        ));
    }

    #[test]
    fn summarize_rejects_truncated_payload_bytes() {
        let truncated = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::FeedForward,
            payload: vec![1, 2, 3],
        };
        let result = FeedForwardBrain::summarize(&truncated);
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }
}
