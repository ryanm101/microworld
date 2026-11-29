# Implementation Plan: Communication and Social Emergence

Covers `SPEC-communication-social.md`. Depends on `SPEC-survival-learning.md`
(done). Does not require `SPEC-cognitive-evolution.md` (benefits from it,
doesn't need it — tabular brains can learn signal associations too).

## Overview

Give individuals the physical capability to vocalise and perceive
arbitrary signals with no predefined meaning, recognize other
individuals through repeated encounters, and engage in primitive social
interactions (resource transfer, cooperation, aggression) — then prove
or disprove communication emergence through paired signals-on/
signals-off experiments rather than asserting it.

## Architecture Decisions

- `VocalSignal` carries its own `acoustic_signature` rather than an
  index looked up against a shared repertoire at perception time —
  matches how physical sound works and avoids assuming both speaker
  and listener share one `SignalRepertoire` instance.
- Attenuation is linear (intensity → 0 at `max_range`), not
  inverse-square — simplest model satisfying "strictly decreases,
  reaches exactly zero at a bound." Swappable later without touching
  callers if a future experiment wants a different curve (see
  Interface Audit below).
- No cross-region signal propagation. A signal is inaudible outside its
  source region unconditionally — enforced in `propagation::perceive`
  before distance is even computed.
- `social::RecognitionMemory` is per-individual, bounded, deterministic
  LRU-style eviction — same discipline as `memory::AssociativeMemory`
  from Phase B.
- Interface audit (communication/propagation): no trait introduced.
  Only one propagation model is needed for any planned experiment
  (signals on/off/randomized varies signal *content*, not the physics
  of how sound travels) — if a future experiment needs two coexisting
  propagation models, `propagation::perceive` is the seam to trait-ify.

## Task List

### C1 — Physical foundation (DONE, this pass)
- [x] C1.1 `communication` crate: `VocalSignal`, `SignalRepertoire`
      (8 canonical arbitrary signatures), no semantic payload anywhere
      in the type system
- [x] C1.2 `communication::propagation`: distance-based linear
      attenuation, inaudible beyond `max_range`, no cross-region
      broadcast
- [x] C1.3 `social::RecognitionMemory`: bounded, deterministic
      least-recently-seen eviction, repeated-encounter persistence

**Checkpoint C1 (done):** 15 tests passing (10 communication + 5
social). Signals have no predefined meaning (enforced by a dedicated
test, not just a design intention); propagation is physically grounded;
recognition persists across repeated encounters. Satisfies Success
Criteria 1 (partially — production, not yet learning) and 3.

### C2 — Learned associations — **done**
- [x] C2.1 Wired via `communication::observe_signal_outcome` (direct
      pass-through, both types are `[f32; 8]`); added
      `AssociativeMemory::strength_for` for observability
- [x] C2.2 Added `motor::ActionKind::Vocalise(u8)` (raw index, no
      `motor`→`communication` dependency). Wiring it into
      `brain-api::ALL_ACTIONS` so a real brain can choose it is a named
      follow-up — out of scope this pass (owned by the concurrently-
      running cognitive-evolution agent)
- [x] C2.3 Integration test proves the real mechanism — with an honest
      finding: `AssociativeMemory` strength tracks exposure count, not
      outcome consistency, so "more reliable → more strongly
      remembered" isn't provable without changing `memory` itself
      (also a named follow-up, not attempted)

**Checkpoint C2 (done):** Success Criterion 2 demonstrated for real —
individuals can learn sound→outcome associations from a real biological
outcome. "Learn to produce signals that improve their own outcomes"
(the second half of Criterion 2) still needs the `ALL_ACTIONS` wiring
above before a real brain can exercise it end to end — tracked as open.

### C3 — Social interaction primitives — **done**
- [x] C3.1 `social::interaction`: resource transfer (extended
      `biology::BiologicalState` with a minimal `carried_resources`
      field — not a full inventory system)
- [x] C3.2 `social::interaction`: aggression/injury (delegates to
      `biology`'s existing bounded health mutation, no duplicated logic)
- [x] C3.3 `social::history::InteractionHistory` — bounded, strict FIFO
      (distinct from recognition's least-recently-seen, since each
      interaction is its own logged event)
- [x] C3.4 `social::imitation::imitate` — generic pseudo-`Experience`
      via the shared `Brain` trait; demonstrated with `Ingest` (not
      `Vocalise`, which still awaits C2's `ALL_ACTIONS` follow-up)

**Checkpoint C3 (done):** Success Criterion 4 demonstrated — resource
transfer (conserved, capped), aggression/injury, and bounded
interaction history all real and tested. 23 tests in `social`, 0
failing workspace-wide. Two items remain open from C2 (`Vocalise` in
`ALL_ACTIONS`; outcome-variance-aware memory strength) — unaffected by
C3, tracked for a future pass.

### C4 — Falsifiability harness — **DONE**
- [x] C4.1 `make experiment-communication [SEED=<n>]` — on-vs-randomized
      comparison in a dedicated, smaller-scoped tick loop
      (`applications/experiment-runner/src/communication_experiment.rs`)
- [x] C4.2 Signal frequency and response-probability measured for real;
      regional divergence and cross-generation transmission explicitly
      scoped out (this experiment has one region, no reproduction —
      neither is meaningful at this scope); live `crates/telemetry`
      wiring deferred to avoid touching the concurrently-running
      web-observatory track's files — see `tasks/
      todo-communication-social.md` for the full scope note
- [x] C4.3 Paired experiment run for real across 5 seeds — a
      consistent, mechanistically-explained effect (randomized
      produces exactly zero positive-prediction opportunities in every
      seed, because a freshly-random signature structurally can't
      repeat within `match_threshold`), reported honestly in
      `docs/experiments/communication-falsifiability.md`

**Checkpoint C4 (= spec done) — DONE:** Success Criterion 5 — the
falsifiable comparison exists and is honestly reported, with a real,
reproducible, explained effect, not an unexplained number. Success
Criterion 6 — a full code-review pass of every file in `communication`/
`social` found one real god's-eye-adjacent shortcut (`RecognitionMemory`
keys on a real `IndividualId` rather than a perceivable appearance
signature, since no such signature exists yet in `senses`/`biology`) —
documented directly in `recognition.rs`, not silently passed; everything
else reviewed clean.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Communication never meaningfully emerges | Low (acceptable per spec) | C4.3 is designed to report a null result honestly, same as Phase B's negative SARSA finding |
| C3.1 needs an inventory/resource-holding model that doesn't fully exist in `biology` | Medium | Check `biology`'s actual state before starting C3.1; extend minimally, don't redesign |
| C4.2's telemetry needs overlap with the web-observatory track's `telemetry` crate | Low | Coordinate before building a second, incompatible telemetry surface |

## Open Questions

- Gestures as a distinct channel from vocal signals — deferred; not
  started in C1-C4, revisit only if vocal-only communication proves too
  limited to produce any measurable signal.
- Scope of §27/§28 group conflict/territorial exclusion — per the
  spec's own Open Questions, scoped to primitives (C3) only; sustained
  "warfare" classification stays observational tooling (C4.2), not a
  system to build.

## Post-checkpoint resolutions (check against this plan before assuming anything below is still open)

Three items this plan's C2-C4 narrative above lists as "tracked as
open"/"named follow-up"/"a real god's-eye-adjacent shortcut" were all
resolved in later rounds, not reflected in the paragraphs above (left
as the point-in-time record of what each checkpoint actually closed):

1. **`Vocalise` → `brain_api::ALL_ACTIONS`** — wired in during
   cognitive-evolution's C8/foraging-fix round (`motor::ActionKind`'s
   `Vocalise(u8)` is now one of the 27 real choosable actions, same as
   every other primitive).
2. **`AssociativeMemory` strength-tracks-exposure-not-consistency** —
   fixed: `observe()` now reinforces only on consistent outcomes and
   penalizes inconsistent ones, so "more reliable → more strongly
   remembered" is provable, not blocked.
3. **`RecognitionMemory`'s god's-eye `IndividualId` shortcut** — fixed:
   it now keys on `biology::AppearanceSignature` (derived from
   perceivable traits, with the intended consequence that similar-
   looking individuals can be confused for one another), not a real
   administrative ID. See `docs/mechanics/social.md`.
