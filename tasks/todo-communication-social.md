# Task List: Communication and Social Emergence

Index in `tasks/plan-communication-social.md`. Spec:
`SPEC-communication-social.md`.

---

## C1 — Physical Foundation (DONE)

#### Task C1.1: `communication` crate — vocal signals
**Description:** `VocalSignal`/`SignalRepertoire`, no predefined meaning.
**Acceptance criteria:**
- [x] No `enum Meaning`/semantic field anywhere (enforced by a dedicated test)
- [x] 8-signature default repertoire, each signature distinct
- [x] Invalid signal id rejected (`Option::None`), not a panic
**Verification:**
- [x] `cargo test -p communication` — 10 tests passing
**Dependencies:** None (new crate, depends on `identifiers`/`motor`)
**Files:** `crates/communication/{Cargo.toml,src/lib.rs,src/signal.rs}`
**Estimated scope:** M

#### Task C1.2: Distance-based propagation
**Description:** Linear attenuation, inaudible beyond `max_range`, no
cross-region broadcast.
**Acceptance criteria:**
- [x] Intensity strictly decreases with distance
- [x] Zero audible beyond `max_range`
- [x] A signal is never perceivable outside its source region, at any
      distance/intensity
**Verification:**
- [x] `cargo test -p communication` (included in the 10 above)
**Dependencies:** C1.1
**Files:** `crates/communication/src/propagation.rs`
**Estimated scope:** S

#### Task C1.3: `social::RecognitionMemory`
**Description:** Bounded repeated-encounter tracking.
**Acceptance criteria:**
- [x] Capacity never exceeded under sustained novel encounters
- [x] Eviction is deterministic (least-recently-seen first)
- [x] Re-encountering a known individual protects it from eviction
**Verification:**
- [x] `cargo test -p social` — 5 tests passing
**Dependencies:** None (new crate, depends on `identifiers`)
**Files:** `crates/social/{Cargo.toml,src/lib.rs,src/recognition.rs}`
**Estimated scope:** S

### Checkpoint C1 (done)
- [x] `cargo test -p communication -p social` — 15/15 passing
- [x] `cargo fmt --check` / `clippy -D warnings` clean on both crates
- [x] Mechanics docs — **not yet written this pass; see note below**
- [ ] Human review before proceeding to C2

**Note on standing requirements:** mechanics docs
(`docs/mechanics/communication.md`, `docs/mechanics/social.md`) were
not written in this pass — time-boxed as a single-slice fork run; the
module-level doc comments in `signal.rs`/`propagation.rs`/
`recognition.rs` cover the same ground (real formulas, config,
reasoning) but aren't yet extracted into the project's standard
`docs/mechanics/*.md` location. **Do this first in the C2 follow-up
pass**, before writing new code, to keep the standing-requirement
discipline intact.

---

## C2 — Learned Associations (not started)

#### Task C2.1: Wire associative memory to real signals
**Description:** `memory::AssociativeMemory` already accepts an
8-float `SensorySignature`; `VocalSignal::acoustic_signature` is
already that shape. Wire a `PerceivedSignal` into an individual's
existing associative memory as a learnable signature.
**Dependencies:** C1 (done), Phase B's `memory` crate (done)
**Files:** likely a new integration point in `crates/communication` or
wherever the per-individual tick loop lives (check
`tests/integration/tests/population.rs` and
`crates/biology/tests/checkpoint_b3_brain_loop.rs` for the established
wiring pattern before inventing a new one)
**Estimated scope:** M

#### Task C2.2: Vocalisation as a brain action
**Description:** Extend the action space so a brain can choose to
vocalise (which signal id, at what intensity) as part of its normal
decide/learn loop.
**Dependencies:** C2.1, `brain-api`/`brain-tabular` (Phase B, done)
**Files:** TBD — likely `motor::ActionKind` extension or a sibling
action type; resolve exact shape before starting
**Estimated scope:** M

#### Task C2.3: Integration test — learned signal-outcome association
**Description:** Prove, not assert, that repeated vocalise-then-eat
produces a measurable associative-memory entry.
**Dependencies:** C2.1, C2.2
**Files:** new integration test, location TBD
**Estimated scope:** S

### Checkpoint C2
- [ ] Success Criterion 2 demonstrated with a real test, not a design doc

---

## C3 — Social Interaction Primitives (not started)

#### Task C3.1: Resource transfer
**Description:** Voluntary resource transfer between two individuals.
**Dependencies:** `biology`'s inventory/resource-holding — **verify
this exists in sufficient form before starting; it may need a small
extension, not a redesign.**
**Files:** `crates/social/src/interaction.rs` (new)
**Estimated scope:** M

#### Task C3.2: Aggression/injury
**Description:** One individual's action reduces another's health,
reusing `biology`'s existing bounded health mutation.
**Dependencies:** C3.1 (shares the `interaction` module)
**Files:** `crates/social/src/interaction.rs`
**Estimated scope:** S

#### Task C3.3: Bounded social interaction history
**Description:** Same capacity-bounded, deterministic-eviction pattern
as recognition/associative memory, now for interaction records.
**Dependencies:** C3.1, C3.2
**Files:** `crates/social/src/interaction.rs` or a sibling module
**Estimated scope:** S

#### Task C3.4: Imitation/observational learning hook
**Description:** An individual observing another's action+outcome can
bias its own policy. Exact mechanism depends on brain architecture —
resolve for tabular SARSA first (e.g. a pseudo-experience injected into
the Q-table), document the limitation for other architectures.
**Dependencies:** C2.2 (vocalisation-as-action pattern, reusable here)
**Files:** `crates/social/src/imitation.rs` (new)
**Estimated scope:** M

### Checkpoint C3
- [ ] Success Criterion 4 demonstrated: resource transfer, cooperation,
      aggression/injury exist and produce measurable history

---

## C4 — Falsifiability Harness (not started)

#### Task C4.1: `make experiment-communication` target
**Description:** Paired signals-on/off/randomized runner, reusing
`experiment-api`'s provenance pattern.
**Dependencies:** C2, C3 substantially done (need real behavior to compare)
**Files:** `applications/experiment-runner` extension, `Makefile`
**Estimated scope:** M

#### Task C4.2: Communication-analysis telemetry
**Description:** Signal frequency/context/response-probability/
regional-divergence/cross-generation-transmission metrics.
**Dependencies:** C4.1. **Coordinate with the web-observatory track's
`telemetry` crate before building a second, incompatible telemetry
surface** — check `tasks/plan-web-observatory.md` for what exists.
**Files:** TBD, likely `crates/telemetry` extension if that crate is
suitable by the time this starts
**Estimated scope:** M

#### Task C4.3: Paired experiment and honest report
**Description:** Multi-seed signals-on vs. signals-off/randomized
comparison, report saved to `docs/experiments/`, null result reported
honestly if that's what happens (same standard as Phase B's SARSA
finding).
**Dependencies:** C4.1, C4.2
**Files:** `docs/experiments/communication-comparison.md` (new)
**Estimated scope:** M

### Checkpoint C4 (= spec done)
- [ ] Success Criterion 5: falsifiable comparison exists, honestly reported
- [ ] Success Criterion 6: code-review pass confirms no god's-eye
      semantic shortcuts anywhere in `communication`/`social` or their
      integration points
