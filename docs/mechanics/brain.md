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
| `max_q_table_entries` | `50_000` | Hard cap on table size. Lower trades memory for forgetting older states sooner under eviction. |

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
