# Brain (`crates/brain/api`, `crates/brain/random`, `crates/brain/tabular`)

The `Brain` trait plus two implementations: a random-action control and
tabular SARSA. Describes the code as it exists today.

## What's actually implemented

### The shared interface (`brain-api`)

```rust
pub trait Brain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent;
    fn learn(&mut self, experience: &Experience);
    fn snapshot(&self) -> BrainSnapshot;
}
```

- `ALL_ACTIONS`: a fixed, ordered array of every concrete action,
  currently 27 entries: the original 13 (`Move`/`Rotate` × 4
  directions, `Grasp`, `Release`, `Ingest`, `Rest`, `NoOp`), 8
  `Vocalise` signals, and 6 appended later (`Strike` × 4 directions,
  `Manipulate`, `PhysicalInteraction` — see
  `docs/mechanics/motor-strike-manipulate-interaction.md`).
  `action_index()` maps an action back to its position in this array —
  tabular brains use this index as a Q-table dimension. **The order is
  load-bearing**: a persisted Q-table keys on these indices, so new
  actions are always appended at the end, never inserted — reordering
  or inserting among existing entries would silently invalidate every
  previously-persisted Q-table.
- `Experience`: one SARSA transition — `observation`, `action`,
  `reward`, `next_observation`, `next_action` (the action that will
  actually be taken next, on-policy), and `terminal`.
- `BrainSnapshot`: an architecture tag (`Random`/`Tabular`) plus an
  opaque `postcard`-serialized payload — a checkpoint path can hold
  these without knowing each brain's internals.
- `Xorshift64Rng`: a hand-rolled, seeded, deterministic PRNG (same
  xorshift64\* style already used by `protocol`'s CRC-32 and
  `transport`'s simulated network) — used by both brains below instead
  of adding the `rand` crate as a dependency.

A brain may propose *any* action; legality is enforced entirely by
`motor::evaluate_action`, never by the brain itself.

### `RandomBrain` (`brain-random`)

The experimental control (SPEC-survival-learning.md §21.2, Success
Criterion 5). `decide()` draws a uniformly random index into
`ALL_ACTIONS`, ignoring the observation entirely. `learn()` is a
deliberate no-op. `snapshot()` returns an empty payload.

### `TabularBrain` (`brain-tabular`)

**Discretisation.** Each of the 64 `Observation` values (already
normalized to `-1.0..=1.0`) is scaled by `buckets_per_dimension` and
rounded to the nearest integer, clamped to
`[-buckets_per_dimension, buckets_per_dimension]`, producing a
`[i8; 64]` state key. This is a **sparse** table keyed only on states
actually visited — not a dense Cartesian table over every possible
bucket combination, which the source spec explicitly calls infeasible.

**Action selection (`decide`).** Epsilon-greedy: with probability
`exploration_rate`, pick a uniformly random action; otherwise pick
`argmax` over `Q(state, ·)` across all 13 actions, breaking ties by
lowest `ALL_ACTIONS` index (deterministic — never arbitrary `HashMap`
iteration order, since lookups go through an explicit loop from index 0
upward, not table iteration).

**Learning (`learn`).** The SARSA update as coded:

```
Q(s,a) ← Q(s,a) + α · ( reward + γ · Q(s′,a′) − Q(s,a) )
```

where `Q(s′,a′)` is forced to exactly `0.0` whenever `experience.terminal`
is `true` — regardless of what `next_action`/`next_observation` happen
to be set to (SPEC-survival-learning.md §21.2's terminal-state rule).
Unvisited `(state, action)` pairs default to `0.0`.

**SARSA(λ) eligibility traces.** Multi-step mechanics where every
intermediate step pays zero biological reward and only the final step
pays off (tool-assisted hunting, vocalisation/communication,
fire-starting — each a 3-4 step setup chain) can't propagate that
terminal reward back through the earlier steps under plain one-step
SARSA above: doing so requires revisiting the *exact* same discretized
state sequence many times under flat epsilon-greedy exploration, which
is close to never happening in practice. `TabularConfig.lambda`
controls a second, parallel table of eligibility traces (one `f32` per
`(state, action)` pair, same key shape as the Q-table, bounded and
evicted the same deterministic least-recently-written way via its own
`max_trace_entries` cap — see `TabularBrain`'s `traces`/
`trace_last_written_at`/`trace_write_order` fields). Each `learn()`
call:
1. Sets the current `(state, action)` pair's trace to exactly `1.0`
   (a *replacing*, not accumulating, trace — see `set_trace`'s doc
   comment for why).
2. Computes the TD error exactly as the one-step formula above.
3. Applies that *one* TD error to every `(state, action)` pair with a
   nonzero trace, not just the current pair —
   `Q(s,a) += α · td_error · trace(s,a)` for each.
4. Decays every trace by `γ · λ`, pruning any that reach exactly `0.0`.

Traces are wiped entirely (not just decayed) at every terminal
transition — episode boundaries sever credit assignment, so nothing
learned in the next episode inherits eligibility from this one.

`lambda` defaults to `0.0`, which makes every trace vanish within the
same `learn()` call it was set in (`γ · 0.0 == 0.0`), collapsing this
whole mechanism back to exactly the one-step formula above — see
`lambda_zero_reproduces_one_step_sarsa_bit_for_bit` for the
bit-for-bit backward-compatibility proof every existing
`docs/experiments/` report was calibrated against. `region-node`'s live
population uses a real, nonzero `lambda` (see its `TABULAR_LAMBDA`
constant); `experiment-runner`'s own `TabularConfig` constructions are
deliberately left at the `0.0` default, since their experiments were
calibrated against one-step SARSA and haven't been re-run against
SARSA(λ).

Two other approaches to this same credit-assignment gap were discussed
and deliberately *not* implemented here, and are recorded rather than
silently dropped: an intrinsic curiosity/novelty reward bonus would be
a genuine departure from this project's own stated principle that
reward is only ever a biological consequence (`biology::calculate_reward`
stays untouched by this feature for exactly that reason) and would need
its own explicit sign-off before ever being built; potential-based
reward shaping would require hand-defining a potential function, which
risks re-encoding exactly the kind of "this specific chain leads to
fire" domain knowledge `SPEC-discovery-and-chronicle.md` and
`SPEC-materials-exploration.md` both deliberately avoid everywhere else
("never guarantee discovery, never grant knowledge"). SARSA(λ) was
chosen instead because it changes only *how credit is assigned* to
reward already received, never *what counts as* reward.

**Bounded capacity.** Every `learn()` call records a monotonically
increasing "last written" tick for the `(state, action)` pair it just
touched (`decide()`'s reads never touch this). Once the table holds more
than `max_q_table_entries`, the entry with the *smallest* last-written
tick is evicted — a real least-recently-written policy, not a cap that
silently stops accepting new entries or an unbounded `Vec`.

**`snapshot()` determinism (fixed during cognitive-evolution C7).** The
Q-table's internal storage is a `HashMap`, whose iteration order
depends on a per-instance random hasher seed, not just its contents.
`snapshot()` sorts entries by `(state, action)` before serializing —
**never** by the `f32` Q-value itself, which has no total order
(NaN) — so two brains with identical learned content always produce
byte-identical checkpoint payloads, regardless of the order their
entries were learned in or which process/instance built the HashMap.
This was a real, latent gap (caught by a new test,
`snapshot_bytes_are_deterministic_regardless_of_q_table_insertion_order`)
that violated SPEC-infrastructure.md §31's "no hash-map iteration
order dependence" principle until fixed — found while verifying
cognitive-evolution's C7 same-architecture conversion round-trip, not
specific to that feature.

## Configuration

`TabularConfig` (all fields public, all used):

| Field | Default | What it changes |
|---|---|---|
| `learning_rate` (α) | `0.1` | How much each update moves `Q` toward the new target. `1.0` makes every update fully overwrite `Q` to the target value; `0.0` makes learning a no-op. |
| `discount_factor` (γ) | `0.9` | How much future value counts. `0.0` makes the brain purely reward-chasing with no planning horizon. |
| `exploration_rate` (ε) | `0.1` | Probability of a random action instead of the greedy one. `0.0` is pure exploitation (deterministic given the table); `1.0` ignores learned values entirely. |
| `buckets_per_dimension` | `5` | State-space granularity. Higher = finer-grained states (slower generalization, more distinct states to learn); lower = coarser (faster generalization, more aliasing between genuinely different situations). |
| `max_q_table_entries` | `500` | Hard cap on table size. Lower trades memory for forgetting older states sooner under eviction. |
| `lambda` (λ) | `0.0` | SARSA(λ) eligibility-trace decay. `0.0` is exactly today's one-step SARSA (every trace vanishes the instant it's used); higher values let a later step's TD error reach further back into earlier steps of the same episode in a single `learn()` call. `region-node` overrides this to a real, nonzero value; `experiment-runner` deliberately does not. |
| `max_trace_entries` | `50` | Hard cap on the eligibility-trace table, independent of `max_q_table_entries` — traces only need to live for one episode's credit-assignment chain, not the Q-table's whole lifetime. |

`RandomBrain::new(seed: u64)` — the only "configuration" is its PRNG
seed, since it has no learned behavior to tune.

## Interface-driven design

`Brain` is this project's established pattern for swappable
per-individual mechanics (parallel to `Transport`/`Storage` from Phase
A) — `RandomBrain` and `TabularBrain` are two real, independent
implementations of the same trait, used interchangeably through
`&mut dyn Brain` (see each crate's `works_through_a_boxed_dyn_brain_trait_object`
test). Future architectures (linear/feed-forward/recurrent/actor-critic,
per `SPEC-cognitive-evolution.md`) implement the same trait rather than
inventing a parallel API.

No further trait was introduced inside `brain-tabular` itself — the
discretisation scheme and eviction policy are internal implementation
details of one brain, not something multiple coexisting
implementations need to swap independently of the `Brain` trait as a
whole.
