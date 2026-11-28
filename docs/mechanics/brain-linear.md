# Brain: Linear architecture (`crates/brain/linear`)

Second `Brain` implementation after tabular SARSA (`docs/mechanics/brain.md`).
Describes the code as it exists today.

## What's actually implemented

- One linear function per action: `Q(s, a) = bias[a] + sum(weight[a][i] * s[i]
  for i in 0..64)`, where `s` is the real 64-value `Observation` vector
  (`Observation::all_values()`), not a discretized version of it.
- `decide()`: epsilon-greedy — with probability `exploration_rate`, pick a
  uniformly random action; otherwise pick `argmax_a Q(s, a)`.
- `learn()`: on-policy linear SARSA (Widrow-Hoff rule). For the taken
  `(observation, action)`:
  ```
  next_value = 0.0                                  if experience.terminal
             = Q(next_observation, next_action)       otherwise (0.0 if no next_action)
  td_error   = reward + discount_factor * next_value - Q(observation, action)
  step       = learning_rate * td_error
  weight[action][i] += step * observation[i]   for every dimension i
  bias[action]      += step
  ```
  This generalizes across *similar* observations immediately (unlike the
  tabular brain, which has no opinion about a state until it's been
  visited) — the cost is that a single large-learning-rate update across
  64 highly-correlated input dimensions can overshoot its target in one
  step (see the test `learn_moves_weights_to_reduce_td_error_on_a_hand_computed_example`
  for a worked example of exactly this).
- `snapshot()`/`from_snapshot()`: all 13×64 weights plus 13 biases,
  serialized via `postcard`. Wrong-architecture-tag and malformed-payload
  cases are rejected with a typed `FromSnapshotError`, not a panic.

## How to tweak this

All in `LinearConfig` (`crates/brain/linear/src/lib.rs`), constructed via
`LinearBrain::new(seed, config)` or `LinearBrain::with_defaults(seed)`:

| Field | Default | Effect of increasing it |
|---|---|---|
| `learning_rate` | `0.01` | Faster adaptation, more overshoot/instability risk |
| `discount_factor` | `0.9` | Weighs future reward more heavily vs. immediate reward |
| `exploration_rate` | `0.1` | More random exploration, less exploitation of the current policy |
| `weight_init_scale` | `0.01` | Larger random initial weights (0.0 = all-zero start) |

## Interface-driven design: no new trait beyond the existing `Brain`

`LinearBrain` implements the project's existing `brain_api::Brain` trait —
the same interface `RandomBrain`/`TabularBrain` use. No second trait was
introduced for this architecture; `Brain` already *is* the swappable-
architecture seam this project established in Phase B.
