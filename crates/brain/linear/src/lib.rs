//! Linear value-approximation brain: one linear function per action,
//! `Q(s,a) = w[a]·s + b[a]`, trained by an on-policy gradient update
//! (linear SARSA / Widrow-Hoff rule). SPEC-cognitive-evolution.md §21.5
//! lists this as the simplest step beyond tabular SARSA — it
//! generalizes across similar states instead of requiring every exact
//! discretized state to be visited before it has any opinion about it.
//!
//! See `docs/mechanics/brain-linear.md` for the formula and tuning.

use brain_api::{action_index, ALL_ACTIONS};
use motor::ActionIntent;
use senses::{Observation, TOTAL_LEN};

/// Tunable knobs for [`LinearBrain`]. See `docs/mechanics/brain-linear.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearConfig {
    /// Gradient step size for the Widrow-Hoff update.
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
}

impl Default for LinearConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.01,
            discount_factor: 0.9,
            exploration_rate: 0.1,
            weight_init_scale: 0.01,
        }
    }
}

/// Returned by [`LinearBrain::from_snapshot`] when the bytes can't be
/// restored into a working brain.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FromSnapshotError {
    #[error("snapshot is tagged {found:?}, not Linear — wrong brain type for this restore path")]
    WrongArchitecture { found: brain_api::BrainArchitecture },
    #[error("failed to decode snapshot payload: {message}")]
    Decode { message: String },
    #[error("payload has {found} weight rows, expected {expected} (one per action)")]
    WrongActionCount { found: usize, expected: usize },
    #[error("weight row {index} has {found} entries, expected {expected} (one per observation dimension)")]
    WrongWeightLength {
        index: usize,
        found: usize,
        expected: usize,
    },
}

/// Checks `found` against the one architecture tag this crate restores
/// (`Linear`), shared by `from_snapshot` and `summarize` — both need
/// the identical check before touching the payload bytes.
fn check_architecture(found: brain_api::BrainArchitecture) -> Result<(), FromSnapshotError> {
    if found != brain_api::BrainArchitecture::Linear {
        return Err(FromSnapshotError::WrongArchitecture { found });
    }
    Ok(())
}

type Weights = [[f32; TOTAL_LEN]; ALL_ACTIONS.len()];
type Biases = [f32; ALL_ACTIONS.len()];

/// Linear value-approximation brain. See the module docs and
/// `docs/mechanics/brain-linear.md`.
pub struct LinearBrain {
    config: LinearConfig,
    rng: brain_api::Xorshift64Rng,
    weights: Weights,
    biases: Biases,
}

impl LinearBrain {
    pub fn new(seed: u64, config: LinearConfig) -> Self {
        let mut rng = brain_api::Xorshift64Rng::new(seed);
        let mut weights: Weights = [[0.0; TOTAL_LEN]; ALL_ACTIONS.len()];
        for row in weights.iter_mut() {
            for w in row.iter_mut() {
                *w = (rng.next_f32_unit() * 2.0 - 1.0) * config.weight_init_scale;
            }
        }
        Self {
            config,
            rng,
            weights,
            biases: [0.0; ALL_ACTIONS.len()],
        }
    }

    pub fn with_defaults(seed: u64) -> Self {
        Self::new(seed, LinearConfig::default())
    }

    /// Reconstruct a brain from a previously captured
    /// [`brain_api::BrainSnapshot`] — mirrors
    /// `brain_tabular::TabularBrain::from_snapshot`'s pattern. `seed`
    /// reseeds the exploration RNG fresh; it isn't part of the
    /// snapshot, so restored exploration *noise* won't replay
    /// bit-for-bit, but every learned weight does.
    pub fn from_snapshot(
        snapshot: &brain_api::BrainSnapshot,
        seed: u64,
        config: LinearConfig,
    ) -> Result<Self, FromSnapshotError> {
        check_architecture(snapshot.architecture)?;
        let (weight_rows, biases): (Vec<Vec<f32>>, Vec<f32>) =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        if weight_rows.len() != ALL_ACTIONS.len() || biases.len() != ALL_ACTIONS.len() {
            return Err(FromSnapshotError::WrongActionCount {
                found: weight_rows.len().max(biases.len()),
                expected: ALL_ACTIONS.len(),
            });
        }

        let mut weights: Weights = [[0.0; TOTAL_LEN]; ALL_ACTIONS.len()];
        for (i, row) in weight_rows.iter().enumerate() {
            if row.len() != TOTAL_LEN {
                return Err(FromSnapshotError::WrongWeightLength {
                    index: i,
                    found: row.len(),
                    expected: TOTAL_LEN,
                });
            }
            weights[i].copy_from_slice(row);
        }
        let mut biases_arr: Biases = [0.0; ALL_ACTIONS.len()];
        biases_arr.copy_from_slice(&biases);

        Ok(Self {
            config,
            rng: brain_api::Xorshift64Rng::new(seed),
            weights,
            biases: biases_arr,
        })
    }

    pub fn config(&self) -> &LinearConfig {
        &self.config
    }

    /// Decode a [`brain_api::BrainSnapshot`] into a human-observable
    /// [`brain_api::CognitiveSummary`] without needing the original
    /// [`LinearConfig`] (unlike [`Self::from_snapshot`]) — the payload's
    /// own vector lengths are self-describing. Per-action stats
    /// summarize that action's weight-vector magnitude (`|w|` across
    /// all `TOTAL_LEN` observation dimensions), not the bias alone.
    pub fn summarize(
        snapshot: &brain_api::BrainSnapshot,
    ) -> Result<brain_api::CognitiveSummary, FromSnapshotError> {
        check_architecture(snapshot.architecture)?;
        let (weight_rows, _biases): (Vec<Vec<f32>>, Vec<f32>) =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let per_action = weight_rows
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
            architecture: brain_api::BrainArchitecture::Linear,
            learned_entries: None,
            per_action,
        })
    }

    /// The approximated value for `(observation, action)`. Exposed for
    /// inspection/testing.
    pub fn q_value(&self, observation: &Observation, action: motor::ActionKind) -> f32 {
        self.q_value_at(observation, action_index(action))
    }

    fn q_value_at(&self, observation: &Observation, action_idx: usize) -> f32 {
        let mut sum = self.biases[action_idx];
        for (w, s) in self.weights[action_idx]
            .iter()
            .zip(observation.all_values())
        {
            sum += w * s;
        }
        sum
    }

    fn best_action_index(&self, observation: &Observation) -> usize {
        let mut best_index = 0;
        let mut best_value = self.q_value_at(observation, 0);
        for index in 1..ALL_ACTIONS.len() {
            let value = self.q_value_at(observation, index);
            if value > best_value {
                best_value = value;
                best_index = index;
            }
        }
        best_index
    }
}

impl brain_api::Brain for LinearBrain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent {
        let roll = self.rng.next_f32_unit();
        let chosen_index = if roll < self.config.exploration_rate {
            self.rng.next_index(ALL_ACTIONS.len())
        } else {
            self.best_action_index(observation)
        };
        ActionIntent {
            kind: ALL_ACTIONS[chosen_index],
        }
    }

    fn learn(&mut self, experience: &brain_api::Experience) {
        let action_idx = action_index(experience.action.kind);
        let current_q = self.q_value_at(&experience.observation, action_idx);

        // SPEC-survival-learning.md §21.2: terminal states have a
        // future action value of exactly zero.
        let next_value = if experience.terminal {
            0.0
        } else {
            match experience.next_action {
                Some(next_action) => {
                    self.q_value_at(&experience.next_observation, action_index(next_action.kind))
                }
                None => 0.0,
            }
        };

        let td_error = experience.reward + self.config.discount_factor * next_value - current_q;
        let step = self.config.learning_rate * td_error;

        for (w, s) in self
            .weights
            .get_mut(action_idx)
            .expect("action_idx is always < ALL_ACTIONS.len()")
            .iter_mut()
            .zip(experience.observation.all_values())
        {
            *w += step * s;
        }
        self.biases[action_idx] += step;
    }

    fn snapshot(&self) -> brain_api::BrainSnapshot {
        let weight_rows: Vec<Vec<f32>> = self.weights.iter().map(|row| row.to_vec()).collect();
        let biases: Vec<f32> = self.biases.to_vec();
        let payload =
            postcard::to_allocvec(&(weight_rows, biases)).expect("weights/biases always serialize");
        brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Linear,
            payload,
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

    #[test]
    fn decide_always_returns_a_legal_action_from_all_actions() {
        let mut brain = LinearBrain::with_defaults(1);
        for i in 0..50 {
            let action = brain.decide(&obs((i as f32 / 50.0) * 2.0 - 1.0)).kind;
            assert!(ALL_ACTIONS.contains(&action));
        }
    }

    #[test]
    fn extreme_valid_observations_never_produce_nan_or_panic() {
        let mut brain = LinearBrain::with_defaults(2);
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
    fn learn_moves_weights_to_reduce_td_error_on_a_hand_computed_example() {
        // All-zero config so the only nonzero signal is the update
        // itself — makes the resulting Q-value hand-computable exactly.
        let config = LinearConfig {
            learning_rate: 0.5,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            weight_init_scale: 0.0,
        };
        let mut brain = LinearBrain::new(3, config);
        let observation = obs(1.0);
        let action = ActionIntent {
            kind: ActionKind::Rest,
        };

        // Before learning: all weights are zero, so Q(s, Rest) = 0.
        assert_eq!(brain.q_value(&observation, ActionKind::Rest), 0.0);

        let experience = Experience {
            observation,
            action,
            reward: 10.0,
            next_observation: observation,
            next_action: None,
            terminal: true,
        };
        brain.learn(&experience);

        // terminal=true => next_value = 0. td_error = reward + 0 - 0 = 10.
        // step = learning_rate * td_error = 0.5 * 10 = 5.
        // Each weight for Rest: 0 + step * s, where s = 1.0 for every
        // dimension (obs(1.0)) => every weight becomes exactly 5.0.
        // bias[Rest] = 0 + step = 5.0.
        // New Q(s, Rest) = bias + sum(w * s) = 5 + (TOTAL_LEN * 5 * 1.0).
        let expected = 5.0 + (senses::TOTAL_LEN as f32) * 5.0;
        let actual = brain.q_value(&observation, ActionKind::Rest);
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );

        // A second example confirms the *direction*, not magnitude, of
        // movement: a small, realistic learning rate must move the
        // post-update Q strictly closer to the target than the
        // pre-update Q was (the large-learning-rate case above
        // legitimately overshoots in one step on 64 correlated,
        // identical-valued dimensions — that's expected gradient
        // behavior for this update rule, not a bug, so it isn't a
        // useful case to assert "moved closer" against).
        let mut small_step_brain = LinearBrain::new(
            7,
            LinearConfig {
                learning_rate: 0.001,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                weight_init_scale: 0.0,
            },
        );
        let target = 10.0;
        let before = small_step_brain.q_value(&observation, ActionKind::Rest);
        small_step_brain.learn(&Experience {
            observation,
            action,
            reward: target,
            next_observation: observation,
            next_action: None,
            terminal: true,
        });
        let after = small_step_brain.q_value(&observation, ActionKind::Rest);
        assert!(
            (after - target).abs() < (before - target).abs(),
            "update did not move Q closer to the reward target: before={before}, after={after}, target={target}"
        );
    }

    #[test]
    fn terminal_experience_ignores_next_action_and_next_observation() {
        let config = LinearConfig {
            learning_rate: 1.0,
            discount_factor: 0.9,
            exploration_rate: 0.0,
            weight_init_scale: 0.0,
        };
        let mut terminal_brain = LinearBrain::new(4, config.clone());
        let mut nonterminal_brain = LinearBrain::new(4, config);

        let observation = obs(0.5);
        let action = ActionIntent {
            kind: ActionKind::Ingest,
        };
        let next_observation = obs(0.9); // deliberately different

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

        // Both brains start with identical (zero) weights for Rest,
        // so next_value for the nonterminal case is 0 too here — to
        // actually exercise the difference, give the nonterminal
        // brain's "next" action a nonzero Q first via a separate learn.
        let mut terminal_brain2 = LinearBrain::new(
            5,
            LinearConfig {
                learning_rate: 1.0,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                weight_init_scale: 0.0,
            },
        );
        let mut nonterminal_brain2 = LinearBrain::new(
            5,
            LinearConfig {
                learning_rate: 1.0,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                weight_init_scale: 0.0,
            },
        );
        // Pre-train Rest to have a large positive value on both.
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
        terminal_brain2.learn(&pretrain);
        nonterminal_brain2.learn(&pretrain);

        terminal_brain2.learn(&terminal_experience);
        nonterminal_brain2.learn(&nonterminal_experience);

        let terminal_q = terminal_brain2.q_value(&observation, ActionKind::Ingest);
        let nonterminal_q = nonterminal_brain2.q_value(&observation, ActionKind::Ingest);
        assert_ne!(
            terminal_q, nonterminal_q,
            "terminal=true must ignore the (now-valuable) next_action, unlike terminal=false"
        );
    }

    #[test]
    fn snapshot_round_trips_weights_and_biases_exactly() {
        let mut brain = LinearBrain::with_defaults(6);
        // Learn a few times so weights/biases are non-default.
        for i in 0..5 {
            let o = obs((i as f32) / 5.0);
            let experience = Experience {
                observation: o,
                action: ActionIntent {
                    kind: ActionKind::Ingest,
                },
                reward: i as f32,
                next_observation: o,
                next_action: None,
                terminal: true,
            };
            brain.learn(&experience);
        }

        let snapshot = brain.snapshot();
        assert_eq!(snapshot.architecture, brain_api::BrainArchitecture::Linear);

        let restored = LinearBrain::from_snapshot(&snapshot, 99, LinearConfig::default())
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
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![],
        };
        let result = LinearBrain::from_snapshot(&wrong, 1, LinearConfig::default());
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongArchitecture {
                found: brain_api::BrainArchitecture::Tabular
            })
        ));
    }

    #[test]
    fn from_snapshot_rejects_truncated_payload_bytes() {
        let truncated = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Linear,
            payload: vec![1, 2, 3],
        };
        let result = LinearBrain::from_snapshot(&truncated, 1, LinearConfig::default());
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }

    #[test]
    fn summarize_reports_real_weight_magnitudes_per_action() {
        let brain = LinearBrain::new(
            7,
            LinearConfig {
                weight_init_scale: 1.0,
                ..LinearConfig::default()
            },
        );
        let snapshot = brain.snapshot();
        let summary = LinearBrain::summarize(&snapshot).unwrap();

        assert_eq!(summary.architecture, brain_api::BrainArchitecture::Linear);
        assert_eq!(summary.learned_entries, None);
        assert_eq!(summary.per_action.len(), ALL_ACTIONS.len());
        // weight_init_scale=1.0 guarantees nonzero random weights, so a
        // real summary must show real (nonzero) magnitude, not zeros.
        assert!(summary.per_action.iter().any(|s| s.max_abs > 0.0));
    }

    #[test]
    fn summarize_rejects_wrong_architecture_tag() {
        let wrong = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![],
        };
        let result = LinearBrain::summarize(&wrong);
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
            architecture: brain_api::BrainArchitecture::Linear,
            payload: vec![1, 2, 3],
        };
        let result = LinearBrain::summarize(&truncated);
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }
}
