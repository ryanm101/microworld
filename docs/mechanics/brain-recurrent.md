# Brain: Recurrent architecture (`crates/brain/recurrent`)

Fourth `Brain` implementation. Describes the code as it exists today.
Unlike `brain-linear`/`brain-feed-forward`/`brain-tabular`, this one is
genuinely **stateful** across calls — read the calling-convention note
below before using it in a tick loop.

## What's actually implemented

Per SPEC-cognitive-evolution.md §21.7's initial approach: a **fixed
reservoir** (never trained) feeding a **trainable linear output layer**:

```
hidden_t = tanh(hidden_bias
               + input_weights · observation_t
               + recurrent_weights · hidden_{t-1})
output_t = output_bias + output_weights · hidden_t
```

- `input_weights`, `recurrent_weights`, `hidden_bias`: drawn once at
  construction from `reservoir_weight_scale`, then **frozen forever**
  — `learn()` never touches them. There is no spectral-radius
  normalization of `recurrent_weights`, so this is a simplified fixed
  reservoir, not a rigorously-tuned echo state network; keep
  `reservoir_weight_scale` modest (default `0.1`) to avoid a saturated
  hidden state.
- `output_weights`/`output_bias`: trainable via the same on-policy
  Widrow-Hoff/linear-SARSA update as `brain-linear`'s output layer —
  only the output layer, consistent with SPEC §21.7 explicitly scoping
  this to "online SARSA updates" of the output layer, not full
  backprop-through-time.
- `decide()` **commits** the reservoir advance: `self.hidden` becomes
  `hidden_t`, and stays that way until the next `decide()` call.
- `learn()` uses `self.hidden` (already `hidden_t`, from the `decide()`
  that produced the experience being learned from) directly for
  `Q(observation, action)`, and performs a **read-only, speculative**
  one-step-ahead reservoir advance (not committed) to evaluate
  `Q(next_observation, next_action)` for the TD target — the real next
  `decide()` call performs this same advance for real and commits it.
- `snapshot()`/`from_snapshot()`: the *entire* state — frozen reservoir
  weights, trainable output weights, and the current `hidden` vector —
  is serialized, not just the trainable part. This guarantees exact
  restoration regardless of what seed `from_snapshot` happens to be
  given, and is why `from_snapshot` doesn't take a `seed` parameter the
  way `brain-linear`'s does.

## Calling convention — read before using

`learn()` assumes it's called with the `Experience` produced by the
**most recent** `decide()` call on the same instance — the ordinary
decide → act → observe outcome → learn tick loop, with no intervening
`decide()` for a different observation in between. Violating this
won't panic, but trains against the wrong hidden state. This is
structural to recurrence, not a bug to fix later.

## How to tweak this

All in `RecurrentConfig` (`crates/brain/recurrent/src/lib.rs`),
constructed via `RecurrentBrain::new(seed, config)` or
`RecurrentBrain::with_defaults(seed)`:

| Field | Default | Effect of increasing it |
|---|---|---|
| `learning_rate` | `0.01` | Faster output-layer adaptation, more overshoot risk |
| `discount_factor` | `0.9` | Weighs future reward more heavily |
| `exploration_rate` | `0.1` | More random exploration |
| `reservoir_size` | `64` | More temporal/representational capacity, more compute |
| `reservoir_weight_scale` | `0.1` | Richer reservoir dynamics, but also more risk of a saturated (all-`±1`) hidden state with no normalization in place |
| `output_weight_init_scale` | `0.01` | Larger random initial output weights |

## Interface-driven design: no new trait beyond the existing `Brain`

`RecurrentBrain` implements the project's existing `brain_api::Brain`
trait — the same interface every other brain architecture uses. No
second trait was introduced; `Brain` already is the swappable-
architecture seam this project established in Phase B. The reservoir's
internal state (`hidden`) is private to this implementation and not
exposed through `Brain` itself — only `decide`/`learn`/`snapshot`,
exactly like every other brain.
