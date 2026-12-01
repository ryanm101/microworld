//! Recurrent brain: a fixed (never-trained) random reservoir feeding a
//! trainable linear output layer. SPEC-cognitive-evolution.md §21.7
//! names this as the initial recurrent approach — "Fixed recurrent
//! reservoir. Trainable output layer. Online SARSA updates" — rather
//! than full backprop-through-time, which this brain deliberately does
//! not implement.
//!
//! This is a simplified fixed reservoir, not a rigorously-tuned echo
//! state network: there is no spectral-radius normalization of the
//! recurrent weight matrix, so keeping `reservoir_weight_scale` modest
//! (the default is deliberately small) matters for avoiding a
//! saturated/runaway hidden state. See `docs/mechanics/brain-recurrent.md`.
//!
//! # Statefulness and calling convention
//!
//! Unlike every other `Brain` implementation in this project, this one
//! carries genuine temporal state (`hidden`) across calls. `learn()`
//! assumes it is called with the `Experience` produced by the *most
//! recent* `decide()` call on the *same* instance — i.e. the normal
//! decide → act → observe outcome → learn tick-loop pattern, with no
//! intervening `decide()` call for a different observation in between.
//! Violating this (e.g. calling `learn()` out of order, or batching
//! several `decide()` calls before any `learn()`) will not panic, but
//! will train against the wrong hidden state.

use brain_api::{action_index, ALL_ACTIONS};
use motor::ActionIntent;
use senses::{Observation, TOTAL_LEN};

/// Tunable knobs for [`RecurrentBrain`]. See
/// `docs/mechanics/brain-recurrent.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct RecurrentConfig {
    /// Gradient step size for the output layer's update.
    pub learning_rate: f32,
    /// SARSA's gamma.
    pub discount_factor: f32,
    /// Probability of taking a uniformly random action instead of the
    /// current best-known one, per `decide()` call.
    pub exploration_rate: f32,
    /// Number of reservoir neurons.
    pub reservoir_size: usize,
    /// The fixed input/recurrent weights and hidden bias are drawn
    /// uniformly from `[-reservoir_weight_scale, reservoir_weight_scale]`
    /// at construction and never change afterward. Kept small by
    /// default (no spectral-radius normalization is performed) to
    /// avoid a saturated/runaway hidden state.
    pub reservoir_weight_scale: f32,
    /// Initial *trainable* output weights are drawn uniformly from
    /// `[-output_weight_init_scale, output_weight_init_scale]`. Zero
    /// disables random init (all start at exactly zero).
    pub output_weight_init_scale: f32,
}

impl Default for RecurrentConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.01,
            discount_factor: 0.9,
            exploration_rate: 0.1,
            reservoir_size: 64,
            reservoir_weight_scale: 0.1,
            output_weight_init_scale: 0.01,
        }
    }
}

/// Returned by [`RecurrentBrain::from_snapshot`] when the bytes can't
/// be restored into a working brain.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FromSnapshotError {
    #[error(
        "snapshot is tagged {found:?}, not Recurrent — wrong brain type for this restore path"
    )]
    WrongArchitecture { found: brain_api::BrainArchitecture },
    #[error("failed to decode snapshot payload: {message}")]
    Decode { message: String },
    #[error("payload has reservoir_size {found}, expected {expected}")]
    WrongReservoirSize { found: usize, expected: usize },
    #[error("a weight row has {found} entries, expected {expected}")]
    WrongRowLength { found: usize, expected: usize },
}

/// Checked by [`RecurrentBrain::from_snapshot`]: every row of a 2-D
/// weight matrix decoded from a snapshot must have exactly `expected`
/// entries. Shared because `input_weights`, `recurrent_weights`, and
/// `output_weights` all need this same per-row check against
/// different expected widths.
fn check_row_lengths(rows: &[Vec<f32>], expected: usize) -> Result<(), FromSnapshotError> {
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

type SerializedPayload = (
    Vec<Vec<f32>>, // input_weights: [reservoir_size][TOTAL_LEN], frozen
    Vec<Vec<f32>>, // recurrent_weights: [reservoir_size][reservoir_size], frozen
    Vec<f32>,      // hidden_bias: [reservoir_size], frozen
    Vec<Vec<f32>>, // output_weights: [ALL_ACTIONS.len()][reservoir_size], trainable
    Vec<f32>,      // output_bias: [ALL_ACTIONS.len()], trainable
    Vec<f32>,      // hidden: [reservoir_size], current recurrent state
);

/// Recurrent brain. See the module docs and
/// `docs/mechanics/brain-recurrent.md`.
pub struct RecurrentBrain {
    config: RecurrentConfig,
    rng: brain_api::Xorshift64Rng,
    /// Frozen at construction, never updated by `learn`.
    input_weights: Vec<Vec<f32>>,
    recurrent_weights: Vec<Vec<f32>>,
    hidden_bias: Vec<f32>,
    /// Trainable.
    output_weights: Vec<Vec<f32>>,
    output_bias: [f32; ALL_ACTIONS.len()],
    /// The reservoir's current state, carried across calls. Updated
    /// (committed) only by `decide()` — see the module-level docs on
    /// calling convention.
    hidden: Vec<f32>,
}

impl RecurrentBrain {
    pub fn new(seed: u64, config: RecurrentConfig) -> Self {
        let mut rng = brain_api::Xorshift64Rng::new(seed);
        let draw = |rng: &mut brain_api::Xorshift64Rng, scale: f32| {
            (rng.next_f32_unit() * 2.0 - 1.0) * scale
        };
        let input_weights = (0..config.reservoir_size)
            .map(|_| {
                (0..TOTAL_LEN)
                    .map(|_| draw(&mut rng, config.reservoir_weight_scale))
                    .collect()
            })
            .collect();
        let recurrent_weights = (0..config.reservoir_size)
            .map(|_| {
                (0..config.reservoir_size)
                    .map(|_| draw(&mut rng, config.reservoir_weight_scale))
                    .collect()
            })
            .collect();
        let hidden_bias = (0..config.reservoir_size)
            .map(|_| draw(&mut rng, config.reservoir_weight_scale))
            .collect();
        let output_weights = (0..ALL_ACTIONS.len())
            .map(|_| {
                (0..config.reservoir_size)
                    .map(|_| draw(&mut rng, config.output_weight_init_scale))
                    .collect()
            })
            .collect();
        let reservoir_size = config.reservoir_size;
        Self {
            config,
            rng,
            input_weights,
            recurrent_weights,
            hidden_bias,
            output_weights,
            output_bias: [0.0; ALL_ACTIONS.len()],
            hidden: vec![0.0; reservoir_size],
        }
    }

    pub fn with_defaults(seed: u64) -> Self {
        Self::new(seed, RecurrentConfig::default())
    }

    pub fn from_snapshot(
        snapshot: &brain_api::BrainSnapshot,
        config: RecurrentConfig,
    ) -> Result<Self, FromSnapshotError> {
        if snapshot.architecture != brain_api::BrainArchitecture::Recurrent {
            return Err(FromSnapshotError::WrongArchitecture {
                found: snapshot.architecture,
            });
        }
        let (input_weights, recurrent_weights, hidden_bias, output_weights, output_bias, hidden): SerializedPayload =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let n = config.reservoir_size;
        if input_weights.len() != n
            || recurrent_weights.len() != n
            || hidden_bias.len() != n
            || hidden.len() != n
        {
            return Err(FromSnapshotError::WrongReservoirSize {
                found: input_weights
                    .len()
                    .max(recurrent_weights.len())
                    .max(hidden_bias.len())
                    .max(hidden.len()),
                expected: n,
            });
        }
        check_row_lengths(&input_weights, TOTAL_LEN)?;
        check_row_lengths(&recurrent_weights, n)?;
        if output_weights.len() != ALL_ACTIONS.len() || output_bias.len() != ALL_ACTIONS.len() {
            return Err(FromSnapshotError::WrongRowLength {
                found: output_weights.len().max(output_bias.len()),
                expected: ALL_ACTIONS.len(),
            });
        }
        check_row_lengths(&output_weights, n)?;
        let mut output_bias_arr = [0.0; ALL_ACTIONS.len()];
        output_bias_arr.copy_from_slice(&output_bias);

        Ok(Self {
            config,
            rng: brain_api::Xorshift64Rng::new(1), // exploration RNG isn't part of state; reseed deterministically.
            input_weights,
            recurrent_weights,
            hidden_bias,
            output_weights,
            output_bias: output_bias_arr,
            hidden,
        })
    }

    pub fn config(&self) -> &RecurrentConfig {
        &self.config
    }

    /// Decode a [`brain_api::BrainSnapshot`] into a human-observable
    /// [`brain_api::CognitiveSummary`] without needing the original
    /// [`RecurrentConfig`] — `reservoir_size` is read directly from the
    /// payload's own vector lengths. Per-action stats summarize the
    /// *trainable output layer* (`output_weights`) magnitude — the
    /// frozen reservoir (`input_weights`/`recurrent_weights`) isn't
    /// per-action, so it isn't represented per-action here.
    pub fn summarize(
        snapshot: &brain_api::BrainSnapshot,
    ) -> Result<brain_api::CognitiveSummary, FromSnapshotError> {
        if snapshot.architecture != brain_api::BrainArchitecture::Recurrent {
            return Err(FromSnapshotError::WrongArchitecture {
                found: snapshot.architecture,
            });
        }
        let (
            _input_weights,
            _recurrent_weights,
            _hidden_bias,
            output_weights,
            _output_bias,
            _hidden,
        ): SerializedPayload =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let per_action = output_weights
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
            architecture: brain_api::BrainArchitecture::Recurrent,
            learned_entries: None,
            per_action,
        })
    }

    /// The reservoir's current recurrent state. Exposed for testing.
    pub fn hidden_state(&self) -> &[f32] {
        &self.hidden
    }

    /// Pure (non-mutating) reservoir step: `hidden_next` from
    /// `observation` and a given previous hidden state.
    fn reservoir_step(&self, observation: &Observation, hidden_prev: &[f32]) -> Vec<f32> {
        let inputs: Vec<f32> = observation.all_values().collect();
        self.input_weights
            .iter()
            .zip(self.recurrent_weights.iter())
            .zip(self.hidden_bias.iter())
            .map(|((input_row, recurrent_row), bias)| {
                let from_input: f32 = input_row
                    .iter()
                    .zip(inputs.iter())
                    .map(|(w, x)| w * x)
                    .sum();
                let from_recurrent: f32 = recurrent_row
                    .iter()
                    .zip(hidden_prev.iter())
                    .map(|(w, h)| w * h)
                    .sum();
                (bias + from_input + from_recurrent).tanh()
            })
            .collect()
    }

    fn output_from_hidden(&self, hidden: &[f32]) -> [f32; ALL_ACTIONS.len()] {
        let mut outputs = [0.0; ALL_ACTIONS.len()];
        for (a, (row, bias)) in self
            .output_weights
            .iter()
            .zip(self.output_bias.iter())
            .enumerate()
        {
            outputs[a] = bias
                + row
                    .iter()
                    .zip(hidden.iter())
                    .map(|(w, h)| w * h)
                    .sum::<f32>();
        }
        outputs
    }

    /// The approximated value for `(observation, action)`, computed as
    /// if `observation` were processed next from the brain's *current*
    /// recurrent state — i.e. exactly what `decide()` would use right
    /// now. Exposed for inspection/testing; does not mutate state.
    pub fn q_value(&self, observation: &Observation, action: motor::ActionKind) -> f32 {
        let hidden_next = self.reservoir_step(observation, &self.hidden);
        self.output_from_hidden(&hidden_next)[action_index(action)]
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

impl brain_api::Brain for RecurrentBrain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent {
        // Commit the reservoir advance — this is the one place
        // `self.hidden` actually changes.
        self.hidden = self.reservoir_step(observation, &self.hidden);
        let outputs = self.output_from_hidden(&self.hidden);

        let roll = self.rng.next_f32_unit();
        let chosen_index = if roll < self.config.exploration_rate {
            self.rng.next_index(ALL_ACTIONS.len())
        } else {
            self.best_action_index(&outputs)
        };
        ActionIntent {
            kind: ALL_ACTIONS[chosen_index],
        }
    }

    fn learn(&mut self, experience: &brain_api::Experience) {
        // Precondition (documented in module docs): `self.hidden` is
        // already the hidden state resulting from the most recent
        // `decide()` call on `experience.observation` — no reservoir
        // step is needed here to get it.
        let action_idx = action_index(experience.action.kind);
        let current_q = self.output_from_hidden(&self.hidden)[action_idx];

        // SPEC-survival-learning.md §21.2: terminal states have a
        // future action value of exactly zero.
        let next_value = if experience.terminal {
            0.0
        } else {
            match experience.next_action {
                // Speculative, read-only reservoir advance: evaluates
                // what the *next* hidden state would be, without
                // committing it — the real next `decide()` call will
                // perform (and commit) this same advance for real.
                Some(next_action) => {
                    let hidden_next =
                        self.reservoir_step(&experience.next_observation, &self.hidden);
                    self.output_from_hidden(&hidden_next)[action_index(next_action.kind)]
                }
                None => 0.0,
            }
        };

        let td_error = experience.reward + self.config.discount_factor * next_value - current_q;
        let delta_output = self.config.learning_rate * td_error;

        for (w, h) in self.output_weights[action_idx]
            .iter_mut()
            .zip(self.hidden.iter())
        {
            *w += delta_output * h;
        }
        self.output_bias[action_idx] += delta_output;
        // input_weights/recurrent_weights/hidden_bias are never
        // touched here — the reservoir is fixed, per SPEC §21.7.
    }

    fn snapshot(&self) -> brain_api::BrainSnapshot {
        let payload: SerializedPayload = (
            self.input_weights.clone(),
            self.recurrent_weights.clone(),
            self.hidden_bias.clone(),
            self.output_weights.clone(),
            self.output_bias.to_vec(),
            self.hidden.clone(),
        );
        let bytes = postcard::to_allocvec(&payload).expect("weights/biases always serialize");
        brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Recurrent,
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

    fn zero_reservoir_config(reservoir_size: usize, learning_rate: f32) -> RecurrentConfig {
        RecurrentConfig {
            learning_rate,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            reservoir_size,
            reservoir_weight_scale: 0.0,
            output_weight_init_scale: 0.0,
        }
    }

    #[test]
    fn decide_always_returns_a_legal_action_from_all_actions() {
        let mut brain = RecurrentBrain::with_defaults(1);
        for i in 0..50 {
            let action = brain.decide(&obs((i as f32 / 50.0) * 2.0 - 1.0)).kind;
            assert!(ALL_ACTIONS.contains(&action));
        }
    }

    #[test]
    fn extreme_valid_observations_never_produce_nan_or_panic() {
        let mut brain = RecurrentBrain::with_defaults(2);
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
    fn hidden_state_changes_across_decide_calls_given_a_nonzero_reservoir() {
        let mut brain = RecurrentBrain::with_defaults(3);
        let before = brain.hidden_state().to_vec();
        brain.decide(&obs(0.7));
        let after = brain.hidden_state().to_vec();
        assert_ne!(
            before, after,
            "a nonzero reservoir must update hidden state on decide()"
        );
    }

    #[test]
    fn learn_updates_only_output_bias_when_reservoir_is_zero() {
        // With every reservoir weight at zero, every hidden neuron is
        // tanh(0) = 0 regardless of input — this makes the
        // hidden-to-output product zero, so only the output bias for
        // the taken action moves. Hand-computable, mirroring the
        // feed-forward brain's equivalent zero-init test.
        let config = zero_reservoir_config(4, 0.5);
        let mut brain = RecurrentBrain::new(5, config);
        let observation = obs(1.0);
        brain.decide(&observation); // commits hidden = all zeros still

        assert_eq!(brain.hidden_state(), [0.0, 0.0, 0.0, 0.0]);

        let action = ActionIntent {
            kind: ActionKind::Rest,
        };
        brain.learn(&Experience {
            observation,
            action,
            reward: 10.0,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });

        // td_error = 10 + 0 - 0 = 10. delta_output = 0.5 * 10 = 5.
        // output_bias[Rest] = 5; output_weights unaffected (hidden=0).
        let q = brain.q_value(&observation, ActionKind::Rest);
        assert!((q - 5.0).abs() < 1e-5, "expected 5.0, got {q}");
        for other in ALL_ACTIONS {
            if other != ActionKind::Rest {
                assert_eq!(brain.q_value(&observation, other), 0.0);
            }
        }
    }

    #[test]
    fn learn_moves_a_nonzero_reservoirs_q_value_closer_to_the_target() {
        let config = RecurrentConfig {
            learning_rate: 0.001,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            reservoir_size: 8,
            reservoir_weight_scale: 0.2,
            output_weight_init_scale: 0.3,
        };
        let mut brain = RecurrentBrain::new(13, config);
        let observation = obs(0.4);
        brain.decide(&observation);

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
    fn learn_never_mutates_the_frozen_reservoir_weights() {
        let mut brain = RecurrentBrain::with_defaults(21);
        let before_input = brain.input_weights.clone();
        let before_recurrent = brain.recurrent_weights.clone();
        let before_bias = brain.hidden_bias.clone();

        let observation = obs(0.6);
        brain.decide(&observation);
        brain.learn(&Experience {
            observation,
            action: ActionIntent {
                kind: ActionKind::Rest,
            },
            reward: 5.0,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });

        assert_eq!(brain.input_weights, before_input);
        assert_eq!(brain.recurrent_weights, before_recurrent);
        assert_eq!(brain.hidden_bias, before_bias);
    }

    #[test]
    fn terminal_experience_ignores_next_action_and_next_observation() {
        let config = zero_reservoir_config(4, 1.0);
        let mut terminal_brain = RecurrentBrain::new(5, config.clone());
        let mut nonterminal_brain = RecurrentBrain::new(5, config);

        let observation = obs(0.5);
        let next_observation = obs(0.9);
        terminal_brain.decide(&observation);
        nonterminal_brain.decide(&observation);

        let action = ActionIntent {
            kind: ActionKind::Ingest,
        };

        // Pre-train Rest (the "next action") to a large value on both.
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
    fn snapshot_round_trips_everything_including_hidden_state_exactly() {
        let mut brain = RecurrentBrain::with_defaults(6);
        for i in 0..5 {
            let o = obs((i as f32) / 5.0);
            brain.decide(&o);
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
            brain_api::BrainArchitecture::Recurrent
        );

        let restored = RecurrentBrain::from_snapshot(&snapshot, RecurrentConfig::default())
            .expect("valid snapshot must restore");

        assert_eq!(restored.hidden_state(), brain.hidden_state());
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
        let result = RecurrentBrain::from_snapshot(&wrong, RecurrentConfig::default());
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
            architecture: brain_api::BrainArchitecture::Recurrent,
            payload: vec![1, 2, 3],
        };
        let result = RecurrentBrain::from_snapshot(&truncated, RecurrentConfig::default());
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }

    #[test]
    fn from_snapshot_rejects_mismatched_reservoir_size() {
        let mut brain = RecurrentBrain::new(1, zero_reservoir_config(4, 0.1));
        brain.decide(&obs(0.5));
        let snapshot = brain.snapshot();

        let result = RecurrentBrain::from_snapshot(&snapshot, zero_reservoir_config(8, 0.1));
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongReservoirSize {
                found: 4,
                expected: 8
            })
        ));
    }

    #[test]
    fn summarize_reports_real_output_layer_magnitudes_per_action() {
        let config = RecurrentConfig {
            output_weight_init_scale: 1.0,
            ..zero_reservoir_config(6, 0.1)
        };
        let brain = RecurrentBrain::new(3, config);
        let snapshot = brain.snapshot();
        let summary = RecurrentBrain::summarize(&snapshot).unwrap();

        assert_eq!(
            summary.architecture,
            brain_api::BrainArchitecture::Recurrent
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
        let result = RecurrentBrain::summarize(&wrong);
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
            architecture: brain_api::BrainArchitecture::Recurrent,
            payload: vec![1, 2, 3],
        };
        let result = RecurrentBrain::summarize(&truncated);
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }
}
