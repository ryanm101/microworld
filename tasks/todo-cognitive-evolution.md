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

## Phase C2 — Feed-forward architecture (not started)
*(Full task breakdown deferred to the follow-up pass that starts this
phase — see `tasks/plan-cognitive-evolution.md` Phase C2 for scope.)*

## Phase C3 — Recurrent architecture (not started)
*(Deferred — see plan.)*

## Phase C4 — Brain genome (not started)
*(Deferred — see plan; resolve module-placement open question first.)*

## Phase C5 — Structural mutation (not started)
*(Deferred — see plan.)*

## Phase C6 — Cognitive energy cost (not started)
*(Deferred — see plan; must integrate with, not duplicate, the existing
`biology` metabolic-consequence mechanic.)*

## Phase C7 — Lifetime architecture conversion (not started)
*(Deferred — see plan.)*

## Phase C8 — Scientific comparison (not started)
*(Deferred — see plan.)*
