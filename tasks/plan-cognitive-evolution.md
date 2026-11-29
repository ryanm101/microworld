# Implementation Plan: Genesis — Cognitive Evolution

Covers `SPEC-cognitive-evolution.md`. Depends on `SPEC-survival-learning.md`
(done — `Brain` trait in `crates/brain-api`, `TabularBrain`, the
scientific comparison harness). Status: this pass implements only
Phase C1 (linear architecture) as a vertical proof; C2–C8 are planned
but not yet built.

## Overview

Let brain architecture itself vary and evolve instead of every
individual running the same fixed tabular SARSA. Add linear/feed-forward/
recurrent architectures behind the existing `Brain` trait, a heritable
brain genome, NEAT-inspired structural mutation, a biological energy
cost tied to brain complexity, lifetime architecture conversion, and a
scientific comparison of `NATURAL_EVOLUTION` vs. fixed-tabular
populations.

## Architecture Decisions

- Every new architecture implements the existing `brain_api::Brain`
  trait exactly like `RandomBrain`/`TabularBrain` do — no parallel API.
- `BrainArchitecture` (in `crates/brain-api`) gains one new variant per
  architecture added (`Linear` first). This is a shared enum touched by
  every brain crate; each phase below extends it by exactly one variant.
- Config-struct-with-`Default`, `from_snapshot`/`snapshot` round-trip,
  and a `docs/mechanics/brain-*.md` doc are the established pattern
  (see `crates/brain/tabular`) — every new architecture follows it.
- No cognitive-evolution crate may modify `crates/biology`'s mutator
  logic directly for energy cost (Phase C6) without its own task —
  not touched in this pass.

## Task List

### Phase C1 — Linear architecture (this pass)
- [x] C1.1 `brain-linear`: per-action linear value approximation
      (`Q(s,a) = w[a]·s + b[a]`), on-policy gradient update, epsilon-greedy
      exploration, config struct, snapshot/restore, mechanics doc.

**Checkpoint C1 (done):** `brain-linear` implements `Brain`; produces
only legal actions; learns via gradient update on real `Experience`;
round-trips through `snapshot`/`from_snapshot`.

### Phase C2 — Feed-forward architecture (done)
- [x] C2.1 `brain-feed-forward`: multilayer feed-forward, tanh
      activation, per SPEC §21.5 (64 inputs, configurable hidden width,
      13 action outputs — this project's real `ALL_ACTIONS` count, not
      the spec's illustrative 16), single-step on-policy backprop. 9
      tests, `docs/mechanics/brain-feed-forward.md`.

### Phase C3 — Recurrent architecture (done)
- [x] C3.1 `brain-recurrent`: fixed (frozen) reservoir + trainable
      output layer (SPEC §21.7's initial approach), online update of
      the output layer only. Genuinely stateful across `decide()`
      calls — documented calling convention. 11 tests,
      `docs/mechanics/brain-recurrent.md`.

**Checkpoints C2/C3 (done):** Both architectures implement `Brain`,
learn from real `Experience`, and round-trip through checkpoint/
restore. Human review pending before starting C4 (brain genome).

### Phase C4 — Brain genome (done)
- [x] C4.1 Brain genome representation — **placement decided: standalone
      crate `crates/brain/genome`**, not a module inside `crates/genome`.
      `crates/genome` is explicitly scoped to biological trait genes and
      its own doc comment excludes cognitive/acquired state; forcing
      brain genome in there would couple it to `brain-api` for no
      benefit. `crates/brain/genome` sits alongside the other
      `crates/brain/*` crates it describes. `BrainGenome` carries
      architecture (reusing `brain_api::BrainArchitecture`),
      learning_rate/discount_factor/exploration_rate/memory_capacity/
      plasticity, and placeholder `neuron_genes`/`connection_genes`
      (NEAT-style, representation only — no mutation operator yet).
      Validated against a configurable `BrainGenomeBounds`, rejecting
      (not clamping) out-of-range or non-finite values. 7 tests,
      `docs/mechanics/brain-genome.md` written. No new trait needed
      (pure data representation).

### Phase C5 — Structural mutation (done)
- [x] C5.1 `crates/evolution`: NEAT-inspired add/remove neuron/
      connection, learning-rate/discount/exploration/plasticity/
      memory-capacity gene perturbation, operating on the Phase C4
      genome representation. "Change activation" gene skipped (no
      field exists for it yet — see `docs/mechanics/evolution-mutation.md`).

**Checkpoint C5 (done):** all five operators deterministic given a
seed; every operator proven to never produce a genome that fails
`BrainGenome::new`'s own validation (property test over 200 seeds for
the hyperparameter perturbation, direct tests for the structural ops).
11 tests. Human review pending before starting C6.

### Phase C6 — Cognitive energy cost (done)
- [x] C6.1 Biological energy cost as a function of neuron count/
      connections/learning operations/memory capacity (SPEC §24.8),
      wired into `crates/biology`'s existing metabolic-consequence
      mechanic (added during Phase B's B5.3 hardening) as an additional
      drain, not a replacement.

**Checkpoint C6 (done):** cost formula never negative, composes with
(not duplicates) the existing exhaustion-to-death path, no dependency
from `biology` onto any `crates/brain/*` crate. 7 tests. Human review
pending before starting C7.

### Phase C7 — Lifetime architecture conversion (done)
- [x] C7.1 Explicit, versioned brain-swap operation: preserve existing
      brain, instantiate new architecture, transfer compatible memory,
      distill policy, validate, activate. Implemented honestly as a
      two-case operation (same-architecture exact restore vs.
      cross-architecture fresh-start, no distillation) rather than
      claiming fidelity the code doesn't have.

**Checkpoint C7 (done):** 6 tests, plus a real pre-existing
`brain-tabular` snapshot-determinism bug found and fixed along the way
(Q-table serialization depended on `HashMap` iteration order). Human
review pending before starting C8.

### Phase C8 — Scientific comparison (done)
- [x] C8.1 `NATURAL_EVOLUTION` vs. fixed-tabular population comparison,
      reusing `experiment-api`/`experiment-runner`'s pattern from
      Phase B, reporting cognitive diversity/complexity metrics (not a
      single intelligence score, per SPEC §35.2). Real 5-seed run,
      `docs/experiments/cognitive-evolution-comparison.md`.

**Checkpoint C8 (= spec done, honest tally — not all 7 pass):** 4 of 7
Success Criteria pass cleanly (1, 3, 5), 2 are partial (2 — mutation is
real but architecture itself never mutates; 4 — cost is measured and
configurable but the survival-affecting claim remains a genuine null,
now on sound footing after fixing a real root cause — see below), 1 is
not satisfied (6 — brain genome isn't in the checkpoint schema yet), 1
is out of this spec's scope to evaluate (7 — needs physical ESP32
hardware, belongs to `SPEC-physical-deployment.md`). Full detail and
reasoning in `tasks/todo-cognitive-evolution.md`'s C8 section. This is
the honest final state of `SPEC-cognitive-evolution.md` as a spec — not
everything it describes is built, and that's reported plainly rather
than rounded up, same standard as every other checkpoint in this
project.

**Follow-up fix (post-checkpoint):** the original C8 null result was
confounded by a project-wide gap — every tick loop used one shared,
auto-regenerating food pool per region instead of real spatially-
distributed foraging, and `energy` had no restoration mechanic at all
(only ever drained). Fixed at the root: `ecology::ForagingGrid` places
real per-tile food patches whose resource *kind* depends on the tile's
terrain (SPEC §14.2/§16 — sets up, but does not itself validate,
future cross-region-divergence experiments), and `Ingest` at a real
patch now restores `energy` in addition to `hunger`. Re-ran C8 with
this fix wired into the cognitive-evolution experiment specifically
(the other Phase B tick loops still use the old model — a named,
separate follow-up, not silently left broken). The re-run shows real
per-seed variance in survival (3.3%-63.3% control, 0%-13.3% natural
evolution) instead of the old floor-saturated 0%/0% — the comparison
itself is now methodologically sound — but natural evolution still
does not show a survival/lifespan advantage over fixed tabular
(Welch's t = -1.30 survival, -0.36 lifespan). See
`docs/experiments/cognitive-evolution-comparison.md` and
`docs/mechanics/ecology.md`/`biology.md` for full detail.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Brain genome (C4) design decided too early, before C2/C3 exist, locks in wrong shape | Medium | Build C2/C3 first; C4 only needs to describe architectures that already exist and are understood |
| Energy cost (C6) double-counts with the existing metabolic-consequence mechanic | Medium | C6 must read `docs/mechanics/biology.md`'s existing starvation/exhaustion mechanic before adding a second drain path |
| Parameter memory (Success Criterion 7) never gets measured until too late | Medium | Measure per-architecture parameter memory as each architecture lands (C1–C3), not deferred to the end |

## Open Questions
- ~~Exact placement of the brain genome~~ — resolved in C4: standalone `crates/brain/genome`.
- Whether C5's structural mutation needs its own crate (`crates/evolution`, already scaffolded) or should live inside the genome module — current scaffold assumes a separate crate; revisit if C4/C5 turn out tightly coupled enough to merge.

## Post-checkpoint note: `ALL_ACTIONS` count is now stale above

C2/C3's entries above say "13 action outputs — this project's real
`ALL_ACTIONS` count." That was true only momentarily — concurrent work
(communication-social's `Vocalise` wiring, then a later round's
`Strike`/`Manipulate`/`PhysicalInteraction` addition) brought the real
count to 27. Each brain architecture's own `docs/mechanics/brain-*.md`
doc and test suite already size themselves off `brain_api::ALL_ACTIONS`
as a const, not a hardcoded literal, so no code is actually stale —
only this plan's prose. Check `brain_api::ALL_ACTIONS.len()` for the
current real count rather than trusting a number written into any
plan/todo file, including this one.
