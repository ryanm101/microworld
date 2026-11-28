# Task List: Genesis — Cognitive Evolution

Index in `tasks/plan-cognitive-evolution.md`. Spec: `SPEC-cognitive-evolution.md`.

---

## Phase C1 — Linear architecture

#### Task C1.1: `brain-linear` — linear value approximation
**Description:** Per-action linear function `Q(s,a) = w[a]·s + b[a]`
over the 64-value `Observation`, epsilon-greedy exploration, on-policy
gradient update (Widrow-Hoff / linear SARSA), config struct,
snapshot/restore, mechanics doc.
**Acceptance criteria:**
- [x] Implements `brain_api::Brain`; `decide()` always returns a legal
      `ActionIntent` from `ALL_ACTIONS`
- [x] `learn()` moves weights in the direction that reduces TD error on
      a hand-computed example
- [x] Extreme-but-valid `Observation` inputs (all -1.0, all 1.0) never
      produce NaN/panic
- [x] `snapshot()`/`from_snapshot()` round-trip weights exactly;
      wrong-architecture snapshot is rejected, not silently accepted
**Verification:**
- [x] `cargo test -p brain-linear`
**Dependencies:** `brain-api` (done)
**Files:** `crates/brain/linear/src/lib.rs`, `crates/brain/api/src/lib.rs`
(add `Linear` variant to `BrainArchitecture`), `docs/mechanics/brain-linear.md`
**Estimated scope:** M

### Checkpoint C1
- [x] `brain-linear` implements `Brain`, learns from real `Experience`,
      round-trips through checkpoint — verified
- [ ] Review with human before starting C2 (feed-forward)

---

## Phase C2 — Feed-forward architecture (done)

#### Task C2.1: `brain-feed-forward`
**Description:** Multilayer feed-forward (one hidden layer, `tanh`
activation, configurable width), single-step on-policy backprop.
**Acceptance criteria:**
- [x] `decide()` returns only legal actions; extreme inputs never
      produce NaN/panic
- [x] Hand-computed gradient test (zero-init case: only output bias for
      the taken action moves) plus a "moves closer to target" sanity
      test on a randomly-initialized network
- [x] Terminal experiences ignore `next_action`/`next_observation`
- [x] `snapshot()`/`from_snapshot()` round-trip exactly; wrong-
      architecture tag, truncated payload, and hidden-size mismatch are
      all rejected with a typed error, not a panic
**Verification:**
- [x] `cargo test -p brain-feed-forward` (9 passing)
**Dependencies:** `brain-api` (done)
**Files:** `crates/brain/feed_forward/src/lib.rs`,
`crates/brain/api/src/lib.rs` (add `FeedForward` variant),
`docs/mechanics/brain-feed-forward.md`
**Estimated scope:** M

### Checkpoint C2
- [x] `brain-feed-forward` implements `Brain`, learns via backprop,
      round-trips through checkpoint — verified
- [ ] Review with human before starting C3 (recurrent)

---

## Phase C3 — Recurrent architecture (done)

#### Task C3.1: `brain-recurrent`
**Description:** Fixed (frozen) random reservoir + trainable linear
output layer, per SPEC §21.7. Genuinely stateful across calls — see
`docs/mechanics/brain-recurrent.md`'s calling-convention note.
**Acceptance criteria:**
- [x] `decide()` commits the reservoir advance; `learn()` uses the
      already-advanced hidden state for `Q(observation, action)` and a
      read-only speculative advance for the TD target
- [x] `learn()` never mutates the frozen reservoir weights (explicit
      test, not just a design claim)
- [x] Hand-computed gradient test (zero-reservoir case) plus a "moves
      closer to target" sanity test on a nonzero reservoir
- [x] `snapshot()`/`from_snapshot()` round-trip the entire state
      (frozen reservoir + trainable output layer + current hidden
      vector) exactly, including reservoir-size-mismatch rejection
**Verification:**
- [x] `cargo test -p brain-recurrent` (11 passing)
**Dependencies:** `brain-api` (done)
**Files:** `crates/brain/recurrent/src/lib.rs`,
`crates/brain/api/src/lib.rs` (add `Recurrent` variant),
`docs/mechanics/brain-recurrent.md`
**Estimated scope:** M

### Checkpoint C3
- [x] `brain-recurrent` implements `Brain`, learns online, round-trips
      through checkpoint including temporal state — verified
- [ ] Review with human before starting C4 (brain genome)

## Phase C4 — Brain genome (done)

#### Task C4.1: `brain-genome` — brain genome representation
**Description:** `BrainGenome` (architecture tag reusing
`brain_api::BrainArchitecture`, learning_rate/discount_factor/
exploration_rate/memory_capacity/plasticity, placeholder
`NeuronGene`/`ConnectionGene` lists) in a new standalone crate
`crates/brain/genome` (see plan doc for the placement decision).
Representation only — no mutation/energy-cost/recombination logic
(those are C5/C6/C7).
**Acceptance criteria:**
- [x] Constructs successfully within configurable `BrainGenomeBounds`
- [x] Out-of-range or non-finite scalar values are rejected, not clamped
- [x] Serde round-trip is exact
**Verification:**
- [x] `cargo test -p brain-genome` (7 passing)
**Dependencies:** `brain-api` (done)
**Files:** `crates/brain/genome/{Cargo.toml,src/lib.rs}`,
`docs/mechanics/brain-genome.md`
**Estimated scope:** M

### Checkpoint C4
- [x] Brain genome representation exists, validated, round-trips
- [x] Review with human before starting C5 (structural mutation)

## Phase C5 — Structural mutation (done)
- [x] C5.1 `crates/evolution::structural_mutation`: `add_neuron`,
      `remove_neuron` (also prunes referencing connections),
      `add_connection`, `remove_connection` (disables, per
      `ConnectionGene`'s NEAT-style retained-but-inactive design),
      `mutate_hyperparameters` (clamped into `BrainGenomeBounds`, never
      produces an invalid genome). All deterministic given a seeded
      `Xorshift64Rng`. 11 tests, `docs/mechanics/evolution-mutation.md`.
      "Change activation function" (from the source spec's mutation
      list) deliberately not implemented — no architecture crate
      exposes a per-genome activation choice to mutate yet.
      No orchestrating `mutate_all` entry point yet — not driven by
      reproduction anywhere (Phase B's `give_birth` only inherits the
      biological trait genome, not a brain genome). No new trait
      introduced (audited — single-algorithm-per-operator case).

## Phase C6 — Cognitive energy cost (not started)
*(Deferred — see plan; must integrate with, not duplicate, the existing
`biology` metabolic-consequence mechanic.)*

## Phase C7 — Lifetime architecture conversion (not started)
*(Deferred — see plan.)*

## Phase C8 — Scientific comparison (not started)
*(Deferred — see plan.)*
