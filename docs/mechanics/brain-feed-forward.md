# Brain: Feed-forward architecture (`crates/brain/feed_forward`)

Third `Brain` implementation, after tabular SARSA (`docs/mechanics/brain.md`)
and linear approximation (`docs/mechanics/brain-linear.md`). Describes the
code as it exists today.

## What's actually implemented

- One hidden layer, `tanh` activation, configurable width (`hidden_size`,
  default 64 per SPEC-cognitive-evolution.md §21.5):
  ```
  hidden[j] = tanh(b1[j] + sum_i(w1[j][i] * observation[i]))   for j in 0..hidden_size
  output[a] = b2[a] + sum_j(w2[a][j] * hidden[j])              for a in 0..ALL_ACTIONS.len()
  ```
  The output layer has **no** activation function — outputs are unbounded
  Q-value estimates, not squashed to `[-1, 1]`.
- `decide()`: epsilon-greedy over `output[a]`, same pattern as the linear
  and tabular brains.
- `learn()`: single-step on-policy backprop (SARSA-style TD error,
  backpropagated through both layers):
  ```
  next_value   = 0.0                                    if terminal
               = Q(next_observation, next_action)          otherwise (0.0 if no next_action)
  td_error     = reward + discount_factor * next_value - Q(observation, action)
  delta_output = learning_rate * td_error

  # Output layer (only the taken action's row — every other action's
  # row is untouched, since only one output was used to compute reward):
  w2[action][j] += delta_output * hidden[j]
  b2[action]    += delta_output

  # Hidden layer, backprop through tanh (d(tanh(z))/dz = 1 - tanh(z)^2),
  # using w2's *pre-update* values — updating w2 first would corrupt
  # this computation:
  delta_hidden[j] = delta_output * w2_before_update[action][j] * (1 - hidden[j]^2)
  w1[j][i] += delta_hidden[j] * observation[i]
  b1[j]    += delta_hidden[j]
  ```
- `snapshot()`/`from_snapshot()`: all four weight matrices/bias vectors,
  serialized via `postcard`. Wrong-architecture-tag, malformed-payload,
  and hidden-size-mismatch (the restoring config's `hidden_size` must
  match what was actually serialized) are all rejected with a typed
  `FromSnapshotError`, not a panic or silent reinterpretation.

## How to tweak this

All in `FeedForwardConfig` (`crates/brain/feed_forward/src/lib.rs`),
constructed via `FeedForwardBrain::new(seed, config)` or
`FeedForwardBrain::with_defaults(seed)`:

| Field | Default | Effect of increasing it |
|---|---|---|
| `learning_rate` | `0.01` | Faster adaptation, more overshoot/instability risk |
| `discount_factor` | `0.9` | Weighs future reward more heavily vs. immediate reward |
| `exploration_rate` | `0.1` | More random exploration, less exploitation |
| `weight_init_scale` | `0.01` | Larger random initial weights (0.0 = all-zero start) |
| `hidden_size` | `64` | More representational capacity, more parameters/compute per decision — SPEC §21.5's 64-neuron candidate is the permanent-world starting point; smaller values (e.g. 4-8) are useful for fast tests |

Changing `hidden_size` changes what a serialized snapshot restores
correctly against — `from_snapshot` must be called with a config whose
`hidden_size` matches the snapshot's, or it fails with
`WrongHiddenSize` rather than silently misinterpreting the bytes.

## Interface-driven design: no new trait beyond the existing `Brain`

`FeedForwardBrain` implements the project's existing `brain_api::Brain`
trait — the same interface every other brain architecture uses. No
second trait was introduced; `Brain` already is the swappable-
architecture seam this project established in Phase B.
