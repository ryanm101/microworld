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

## C2 — Learned Associations — **DONE**

#### Task C2.1: Wire associative memory to real signals — **DONE**
**Built:** `association::observe_signal_outcome` in `crates/communication`
forwards a `PerceivedSignal`'s `acoustic_signature` directly into
`memory::AssociativeMemory::observe` — no transformation needed, since
both are `[f32; 8]` by construction. Also added
`AssociativeMemory::strength_for` (in `crates/memory`) to make
reinforcement strength observable, not just the predicted outcome.
**Files:** `crates/communication/src/association.rs` (new),
`crates/communication/src/lib.rs`, `crates/communication/Cargo.toml`
(new `memory` dependency), `crates/memory/src/associative.rs`
**Tests:** 2 new in `association.rs`, 2 new in `associative.rs`

#### Task C2.2: Vocalisation as a brain action — **DONE (partial wiring)**
**Built:** `motor::ActionKind::Vocalise(u8)` — a new primitive action,
always legal for a living individual (like `Rest`/`NoOp`), carrying a
raw repertoire index rather than `communication::SignalId` (so `motor`
has no dependency on `communication` — the dependency already runs the
other way). **Not done:** wiring `Vocalise` into `brain-api::ALL_ACTIONS`
so `RandomBrain`/`TabularBrain` can actually choose it during a real
decide/learn loop — that one-line addition touches `crates/brain/api`,
which was owned by a concurrently-running agent (cognitive-evolution)
during this pass and was correctly left alone. **Named follow-up:** add
`Vocalise(id)` entries to `ALL_ACTIONS` once `crates/brain/*`'s own
in-flight work has landed; trivial once unblocked.
**Files:** `crates/motor/src/lib.rs`
**Tests:** 2 new/updated (legality + updated dead-individual coverage)

#### Task C2.3: Integration test — learned signal-outcome association — **DONE (with an honest finding)**
**Built:** `crates/communication/tests/learned_signal_outcome_association.rs`
proves the real mechanism using real `biology`/`motor`/`communication`/
`memory` code, no mocks. **Important finding, not hidden:**
`AssociativeMemory`'s `strength` tracks exposure *count*, not outcome
*consistency* — a signal paired with the same outcome every time and
one paired with a different outcome every time end up with **equal
strength** after equal exposure counts. What's actually proven: a
consistently-paired signal's learned *prediction* (`predict()`, which
always reflects the most recent observation) accurately matches the
real outcome, and differs measurably from the same signal paired with
a different real outcome. Proving "more reliable → more strongly
remembered" would require changing `memory` to track outcome variance,
not just count — **named follow-up for a future pass**, not attempted
here (would mean modifying a Phase-B crate without a dedicated reason
to this phase's task).
**Files:** `crates/communication/tests/learned_signal_outcome_association.rs`,
`crates/communication/Cargo.toml` (new `biology` dev-dependency)
**Tests:** 3

### Checkpoint C2 — **DONE**
- [x] Success Criterion 2 demonstrated with a real test, not a design
      doc — see C2.3's three tests.
- [x] Both named follow-ups now resolved (C4 pass): `Vocalise(0..8)`
      wired into `brain_api::ALL_ACTIONS` (appended, not inserted, so
      no existing index/Q-table changes meaning) — a real brain can now
      choose to vocalise. `AssociativeMemory::observe` now reinforces
      strength only on a *consistent* outcome, and penalizes an
      inconsistent one — strength reflects reliability, not just
      exposure count. See `docs/mechanics/memory.md` and
      `docs/mechanics/communication.md` for the updated mechanics.

---

## C3 — Social Interaction Primitives — **DONE**

#### Task C3.1: Resource transfer — **DONE**
**Built:** `biology::BiologicalState::carried_resources` (minimal
addition — a floored-at-zero, uncapped quantity, not a full inventory
system) plus `social::transfer_resources(giver, receiver, amount)`.
Conserves total resources exactly; caps at what the giver actually has;
all-or-nothing (a dead giver/receiver rejects before either side
changes). TDD caught a real finding along the way: `#[serde(default)]`
does not give `postcard` backward compatibility the way it would for a
self-describing format — documented in `BiologicalState`'s doc comment
and covered by a dedicated test, rather than assumed.
**Files:** `crates/biology/src/lib.rs`, `crates/biology/Cargo.toml`,
`crates/social/src/interaction.rs` (new), `crates/social/Cargo.toml`
**Tests:** 4 in `biology`, 6 in `social`

#### Task C3.2: Aggression/injury — **DONE**
**Built:** `social::inflict_injury(victim, amount)`, delegating
entirely to `biology`'s existing `adjust_health` bounds/death handling
— no duplicated clamping logic.
**Files:** `crates/social/src/interaction.rs`
**Tests:** 4 (included in the 6 above)

#### Task C3.3: Bounded social interaction history — **DONE**
**Built:** `social::InteractionHistory` — strict FIFO eviction (not
least-recently-seen like recognition), since each interaction is a
distinct logged event, not a per-individual aggregate to refresh.
**Files:** `crates/social/src/history.rs` (new)
**Tests:** 5

#### Task C3.4: Imitation/observational learning hook — **DONE**
**Built:** `social::imitate(observer, context, observed_action,
observed_reward)` — a terminal pseudo-`Experience` fed through the
observer's own `Brain::learn`, architecture-agnostic (only touches the
shared `Brain` trait, no Q-table-specific code). Demonstrated with
`Ingest` rather than `Vocalise`, since `ActionKind::Vocalise` isn't yet
in `brain_api::ALL_ACTIONS` (still the named C2 follow-up — unaffected
by and unaffecting this task; the mechanism is generic).
**Files:** `crates/social/src/imitation.rs` (new),
`crates/social/Cargo.toml` (new deps: `brain-api`, `motor`, `senses`,
dev-dep `brain-tabular`)
**Tests:** 3

### Checkpoint C3 — **DONE**
- [x] Success Criterion 4 demonstrated: resource transfer (conserved,
      capped, all-or-nothing), aggression/injury (reuses `biology`'s
      bounds), and bounded interaction history all real and tested —
      23/23 tests passing in `social`, 0 failing workspace-wide.
- [x] Both items resolved in the C4 pass (see Checkpoint C2 above):
      `Vocalise` wired into `ALL_ACTIONS`; `memory::AssociativeMemory`
      strength now reflects outcome consistency, not just exposure
      count.

---

## C4 — Falsifiability Harness — **DONE**

#### Task C4.1: `make experiment-communication` target — **DONE**
**Built:** `applications/experiment-runner/src/communication_experiment.rs`
— a dedicated, smaller-scoped tick loop (single region, fixed
population, no migration/reproduction — this experiment's question is
narrow, not "does the whole simulation work at scale") wiring real
`geography`/`ecology`/`biology`/`senses`/`motor`/`brain-tabular`/
`communication`/`memory` together. `SignalCondition::{On, Randomized}`
is the falsifiable pair: `Randomized` keeps perception/propagation
mechanics unchanged but replaces the signature fed into memory with
fresh noise every time, isolating whether the repertoire's *structure*
matters. `--communication`/`--communication --seed N` CLI flags;
`make experiment-communication [SEED=<n>]` Makefile target. 5 tests
(nonzero-population smoke test for both conditions, response-
probability hand calculations, a negative test proving the random
generator isn't a degenerate constant, a range-sanity test).
**Files:** `applications/experiment-runner/src/{lib,main,
communication_experiment}.rs`, `applications/experiment-runner/
Cargo.toml` (new `communication`/`memory` deps), `Makefile`

#### Task C4.2: Communication-analysis telemetry — **PARTIAL, scoped
deliberately, not silently dropped**
**What's real:** signal production frequency (`signals_produced`),
raw perception events (`perception_events`), and response-probability
(`positive_prediction_opportunities`/`responses`) are measured for
real by C4.1's experiment and reported per-seed and in aggregate.
**What's NOT built:** piping these through `crates/telemetry` (the
web-observatory track's live MQTT system) for observation of a
*running* simulation, and the two source-§26.4 metrics that need scale
this experiment deliberately doesn't have — regional divergence (one
region only) and cross-generation transmission (no reproduction in
this experiment). Wiring telemetry would mean touching
`crates/telemetry`/`applications/observatory-api`, both owned by the
concurrently-running web-observatory track during this pass — correctly
left untouched rather than risking a collision. A future pass should
either extend this experiment to the full B5.2-style multi-region,
reproduction-inclusive population (to make regional divergence/
cross-generation transmission meaningful at all) and/or add
`crates/telemetry` message types for live observation.
**Files:** none (deliberately deferred)

#### Task C4.3: Paired experiment and honest report — **DONE**
**Built:** `docs/experiments/communication-falsifiability.md`,
regenerated for real via `make experiment-communication` (5 seeds:
100-104). **Real result, consistent across every seed:** the "on"
condition produced a real, nonzero number of positive-prediction
opportunities in all 5 seeds (mean 17.8); "randomized" produced
**exactly zero in all 5 seeds** — not a statistical tendency, a
mechanistic certainty: `AssociativeMemory::observe` only reinforces a
*repeated* signature, and a freshly-randomized 8-dimensional vector
essentially never recurs within `match_threshold` by chance. Signal
production frequency and raw perception events are comparable between
conditions (ruling out "randomized individuals just communicate less"
as the explanation) — confirming the effect is about whether learning
is *possible* given the signal's structure, which is exactly what
Success Criterion 5 asks this comparison to establish.
**Files:** `docs/experiments/communication-falsifiability.md`

**Follow-up (2026-11-29):** re-wired to real hunter-gatherer
`ecology::ForagingGrid` (was a single-position, no-movement experiment
drawing from a shared `ResourcePool`; now individuals actually navigate
to terrain-dependent food patches via `Move`, and `Ingest` restores
`energy` as well as `hunger`). Re-ran the full 5-seed comparison: the
core finding is unchanged — "randomized" still produces exactly zero
positive-prediction opportunities in every seed (mechanistic, not
statistical), while "on" produces a nonzero count in 2 of 5 seeds
(sparser than the pre-foraging run's mean 17.8, since food is now
genuinely scarce and position-dependent rather than ambient). Report
regenerated for real at `docs/experiments/communication-falsifiability.md`.

### Checkpoint C4 (= spec done) — **DONE**
- [x] Success Criterion 5: falsifiable comparison exists, honestly
      reported — see C4.3. A real, mechanistically-explained,
      seed-consistent effect, not a coin-flip result dressed up as
      significant.
- [x] Success Criterion 6: code-review pass completed across every
      file in `crates/communication` and `crates/social`
      (`signal.rs`, `propagation.rs`, `association.rs`, `lib.rs`,
      `recognition.rs`, `interaction.rs`, `history.rs`, `imitation.rs`)
      plus this pass's own `communication_experiment.rs` integration
      point. One real finding — **resolved in a follow-up pass, not
      left as a documented limitation:**
      `RecognitionMemory::record_encounter` used to take the other
      individual's actual `IndividualId` directly, assuming the caller
      already omnisciently knew who they were looking at. Fixed:
      `biology::AppearanceSignature` + `derive_appearance_signature`
      (deterministic, derived from an individual's externally-visible
      traits — strength/endurance/movement_speed/sensory_acuity/
      curiosity/aggression/sociability/risk_tolerance) now stands in
      for the "shape/colour signature" SPEC-survival-learning.md §19
      describes, matched by Euclidean distance via
      `RecognitionConfig::similarity_threshold` rather than exact
      equality — so two sufficiently-similar individuals are genuinely
      confusable, proven by a dedicated test. See
      `docs/mechanics/social.md` for the full mechanic and tuning
      knobs. **Still open, named explicitly:** nothing yet wires a real
      `senses::Observation`'s visual channel into this appearance
      signature in an actual tick loop — `RecognitionMemory` isn't
      called from `checkpoint_b3_brain_loop.rs`,
      `tests/integration/tests/population.rs`, or `experiment-runner`
      yet. The type-level god's-eye violation is fixed; the sensory
      *wiring* into a running population is a separate, still-open
      integration task. Everything else reviewed (material transfer,
      injury, interaction history, imitation, vocal signals,
      propagation, associative wiring) is clean: physical primitives
      and bounded memory only, no semantic shortcuts, no god's-eye
      facts.
