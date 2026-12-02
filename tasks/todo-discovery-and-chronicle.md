# Task List: Discovery and Chronicle

Index in `tasks/plan-discovery-and-chronicle.md`. Spec:
`SPEC-discovery-and-chronicle.md`.

## STATUS: ALL PHASES (D1-D7) COMPLETE

Built via sequential/parallel subagent dispatch, each phase gated on
the prior where a real dependency existed. Full detail per task is in
each phase's section below; this is the honest top-level tally.

**All 9 Success Criteria from `SPEC-discovery-and-chronicle.md` met:**
1. `Grasp`/`Manipulate` real consequence — done, end-to-end (D1.1-D1.3)
2. Tool-gated `Ingest` (hard-fail live prey, `Carrion` exempt) — done,
   end-to-end (D1.4)
3. Chronicle event detection — done, wired into real `region-node`
   tick loop (D2.1-D2.2 + consolidated wiring task)
4. Cultivation detection (`SustainableHarvestObserved`), zero new
   simulation mechanics — done (D3.1 + wiring task)
5. Era classification (resource-usage rolling window, Bronze/Iron Age
   structurally unrepresentable) — done (D4.1)
6. Observer narrator (English sentences, not labels; `character.rs`'s
   measurement kept separate from `narrator.rs`'s prose) — done
   (D4.2-D4.3)
7. Population self-naming (numeric signal-derivation, no word lists,
   cross-region distinctness proven) — done (D5.1)
8. Periodic digest + `observatory-api` endpoints + `web/observatory`
   News tab — done, **verified in a real browser against the live
   running cluster** (real events, correct period-switching, honest
   `DeathCause::Unknown` reporting) (D6.1-D6.3 + checkpoint-persistence
   task)
9. Architectural review (zero `&mut` from chronicle into simulation
   state) — done, independent fresh-context review, verdict **APPROVE**,
   zero critical/required findings (D7.1)

**Two minor optional items noted by the D7.1 review, not blocking:**
- `region-node` builds an `IndividualSnapshot` every tick for every
  individual including long-retained corpses, purely so
  `detect_events` can check a death-tick match that's almost always
  false — harmless wasted work, a future micro-optimization, not a
  correctness issue.
- `codex_intention_review.md`/`codex_review1.md` are stray untracked
  files at the repo root unrelated to this spec (pre-existing, not
  created by this work) — worth a separate cleanup pass.

**Nothing has been committed.** Every task was instructed to leave
changes unstaged for coordinator/human review. `git status --short`
shows the full accumulated diff across `crates/{ecology,simulation-core,
persistence,chronicle}`, `applications/{region-node,observatory-api}`,
and `web/observatory`, plus the new `crates/chronicle/` directory.

**Full workspace verification (final, independent re-run):**
`cargo build --workspace` clean; `cargo test --workspace --no-fail-fast`
— zero failures across two consecutive full runs, including both
previously-flagged-as-occasionally-flaky Raft tests passing cleanly;
`cargo clippy --workspace --all-targets -- -D warnings` clean.

---

## D1 — Tool Physics Foundation

#### Task D1.1: `ecology::ResourceKind::Carrion` + raw-material placement
**Description:** Add `ResourceKind::Carrion` (already-dead animal
matter, same energy tier as `AnimalBiomass`/`Fish`, never requires a
tool). Add loose, GRASP-able raw-material objects (real
`materials::MaterialProperties` values) placed on terrain, reusing
`ecology::ForagingGrid`'s existing placement-probability machinery
rather than a second system. Resolve at task start: do raw materials
live inside `ForagingGrid` itself or a sibling structure (spec's Open
Question) — raw materials must never be `Ingest`-able.
**Acceptance criteria:**
- [ ] `Carrion` is placed via the same placement-probability/weighting
      machinery as every other `ResourceKind`, not a parallel system
- [ ] A raw-material object is never consumable via `Ingest` (dedicated
      negative test)
- [ ] `energy_restored_per_unit_food(Carrion)` matches the existing
      `AnimalBiomass`/`Fish` tier (0.12), not the gathered tier
**Verification:**
- [ ] `cargo test -p ecology`
**Dependencies:** None (extends existing `ecology` types)
**Files:** `crates/ecology/src/{lib,foraging}.rs`
**Estimated scope:** M

#### Task D1.2: Held-object state + real `Grasp`/`Release` consequence
**Description:** A bounded, small held-object slot per individual
holding real `materials::MaterialProperties` (never a `ToolKind` enum),
populated only via `Grasp` evaluated through
`motor::evaluate_action_with` — no backdoor. Resolve at task start:
exact struct placement (spec's Open Question) — likely
`simulation_core::SimIndividual`, confirm before writing.
**Acceptance criteria:**
- [ ] `Grasp` on an adjacent raw-material object populates the held
      slot; `Release` clears it back to the environment
- [ ] No code path sets the held slot without a `Grasp` action intent
      actually being evaluated (property-based test, per spec's Testing
      Strategy)
- [ ] Held-slot state round-trips through checkpoint serialization
      (extends `persistence`'s existing additive schema-version pattern
      — do not break old checkpoints)
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node -p persistence`
**Dependencies:** D1.1
**Files:** `crates/simulation-core/src/lib.rs`,
`applications/region-node/src/main.rs`, `crates/persistence/src/checkpoint.rs`
**Estimated scope:** M

#### Task D1.3: `Manipulate` → `materials::interactions::combine`/`separate`
**Description:** Wire the existing, currently-unused `Manipulate`
action to actually call `materials::interactions::combine`/`separate`
on held+adjacent objects — `Manipulate`'s doc comment already
anticipates this; this task is purely the wiring, not new physics.
**Acceptance criteria:**
- [ ] `Manipulate` on two held/adjacent raw objects produces the exact
      same result `combine` already produces in isolation (regression
      test proving pass-through, not reimplementation)
- [ ] A `CraftedObject`-worthy combine event is observable (read by D2.2
      later; this task just needs the real state change to exist)
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node`
**Dependencies:** D1.2
**Files:** `crates/simulation-core/src/lib.rs`
**Estimated scope:** S

#### Task D1.4: Tool-gated `Ingest`
**Description:** `Ingest` on a *live* hunted `ResourceKind`
(`AnimalBiomass`/`Fish`) without a held object meeting a minimum
sharpness/hardness is a hard `ActionError` — zero food, zero energy.
With a qualifying held object, effort scales continuously via
`materials::processing::effort_multiplier`. `Ingest` on `Carrion` never
hard-fails regardless of held object, but still benefits from
`effort_multiplier` if one is held.
**Acceptance criteria:**
- [ ] Hard failure (not merely a penalty) for live hunted kinds with no
      qualifying held object — dedicated test, not inferred from the
      penalty curve's low end
- [ ] Effort scales continuously with held-object sharpness/hardness
      (parametrized test across a range of values, confirming a curve)
- [ ] `Carrion` always succeeds regardless of held object
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node -p motor`
**Dependencies:** D1.1, D1.2, D1.3
**Files:** `crates/simulation-core/src/lib.rs`, `crates/motor/src/lib.rs`
**Estimated scope:** M

### Checkpoint D1
- [ ] Success Criteria 1 and 2 demonstrated by real tests, not design
      doc — tool-gated hunting and `Manipulate`'s real consequence both
      exercised against actual `region-node` state
- [ ] `make build && make test && make lint` clean
- [ ] Review with human before proceeding to D2

---

## D2 — Chronicle Foundation

#### Task D2.1: `crates/chronicle` scaffolding + architectural read-only test
**Description:** New crate. `Event` enum (`ToolAssistedHuntSucceeded`,
`ScavengedCarrion`, `CraftedObject`, `SignalOutcomeAssociationLearned`,
`SustainableHarvestObserved`, `IndividualDied{cause}`,
`EraTransitioned`, `PopulationNamed`) + bounded per-region event log.
Write the architectural constraint test *first*, before any detection
logic: no function in this crate may take `&mut` to a simulation-state
type.
**Acceptance criteria:**
- [ ] Every public function in `crates/chronicle` takes simulation state
      by `&` only (checked by direct inspection of every public
      signature, recorded as a code-review item since Rust can't assert
      this at compile time across crate boundaries)
- [ ] Event log is bounded (FIFO eviction, same discipline as
      `social::InteractionHistory`)
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** None (new crate)
**Files:** `crates/chronicle/{Cargo.toml,src/lib.rs,src/events.rs}`
**Estimated scope:** S

#### Task D2.2: Real event detection
**Description:** Detect, from real `region-node`/`simulation-core`
state (not synthetic fixtures only): first tool-assisted successful
hunt, first scavenged-carrion event, first combine/craft event, deaths
by cause (reusing existing `death_ticks`/cause data), signal/outcome
associations crossing a defined confidence threshold (reusing
`communication::observe_signal_outcome`'s output).
**Acceptance criteria:**
- [ ] Event detection is a pure function of a population snapshot + tick
      (same input → same output, no hidden mutable state)
- [ ] Each event kind has a dedicated test proving it fires on the real
      triggering condition and not otherwise (no false positives on
      adjacent-but-different conditions, e.g. a non-fatal injury does not
      emit `IndividualDied`)
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D2.1, D1.4 (needs D1's real tool-use/carrion events to
detect), Checkpoint A5-equivalent reproduction/death wiring (already DONE
in master `tasks/todo.md`)
**Files:** `crates/chronicle/src/events.rs`
**Estimated scope:** M

### Checkpoint D2
- [ ] Success Criterion 3 demonstrated against real `region-node` state
- [ ] `cargo test -p chronicle` green, workspace build/lint clean
- [ ] Review with human before proceeding to D3

---

## D3 — Cultivation Detection

#### Task D3.1: `SustainableHarvestObserved` detection
**Description:** Detect the already-real sustainable-harvesting pattern
(an individual repeatedly returning to the same patch across multiple
visits without ever driving it to exactly `0.0`) from existing
`ecology::ForagingGrid` data. Resolve at task start: whether this is
derivable from existing data alone or needs a small, additive per-patch
"last harvested by" record (spec's narrower Open Question).
**Acceptance criteria:**
- [ ] A sustained non-depleting revisit pattern produces exactly one
      `SustainableHarvestObserved` event (not one per revisit)
- [ ] A patch driven to exactly `0.0` never produces this event
- [ ] Zero new simulation mechanics added — confirmed by code review,
      not just by the test passing (per spec's explicit requirement)
**Verification:**
- [ ] `cargo test -p chronicle -p ecology`
**Dependencies:** D2.1, D2.2
**Files:** `crates/chronicle/src/events.rs`, possibly
`crates/ecology/src/foraging.rs` (only if the per-patch record proves
necessary — confirm first)
**Estimated scope:** M

### Checkpoint D3
- [ ] Success Criterion 4 demonstrated; code-review confirms no new
      mechanic was added
- [ ] Review with human before proceeding to D4

---

## D4 — Era, Character, and the Observer

#### Task D4.1: `EraClassifier`
**Description:** Rolling window of primary-resource-usage composition
(fraction of consumed energy over the last N ticks attributable to each
`ResourceKind`/tool-tier, reusing `energy_restored_per_unit_food`'s
existing per-kind accounting) mapped to an honestly-scoped era label
set. Output type must make Bronze/Iron Age unrepresentable (enum with
only reachable variants), not just undocumented.
**Acceptance criteria:**
- [ ] Classifier input is the rolling window, not a time-since-
      transition counter (dedicated test: identical resource-usage
      composition at tick 10 and tick 10,000 classifies identically)
- [ ] A population oscillating right at a threshold produces a smoothed
      rolling-window output, not a relabel on every single-tick blip
- [ ] The era enum has no variant that cannot actually be produced
      (Bronze/Iron Age do not exist as variants at all)
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D2.1
**Files:** `crates/chronicle/src/era.rs`
**Estimated scope:** M

#### Task D4.2: `character` — social dynamics measurement
**Description:** Measures (does not narrate) population-level
cooperation/aggression rates from `social::InteractionHistory`'s
`ResourceTransfer`/`Injury` records, and resource-holding inequality
from the distribution of `BiologicalState::carried_resources` across
living individuals. Produces structured facts only — no label, no
English.
**Acceptance criteria:**
- [ ] Cooperation/aggression rates computed correctly against a
      synthetic `InteractionHistory` with known expected rates
- [ ] Inequality measure computed correctly against a synthetic
      resource distribution with a known expected value (e.g. a simple
      Gini-style or max/mean ratio, calibrated against real measured
      distributions before thresholds are locked in, per spec)
- [ ] No English string, label, or enum resembling "Democracy"/
      "Dictatorship"/"Oligarchy" appears anywhere in this module
      (grep-able negative check)
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D2.1
**Files:** `crates/chronicle/src/character.rs`
**Estimated scope:** M

#### Task D4.3: `narrator` — the Observer
**Description:** Templates `era`/`character`/recent `events` into
readable English sentences. Template-only this pass (no LLM — see
spec's deferred Open Question). Must never borrow
`crates/consensus`'s Raft leader or `GatewayCapabilities`-selected
gateway as a stand-in for population leadership.
**Acceptance criteria:**
- [ ] Same structured facts in → same English sentence out (exact-string
      testable, since this is template-only)
- [ ] A dedicated test proves no function in this module accepts a
      `NodeId` or references `crates/consensus`/`GatewayCapabilities` at
      all (import-level check, not just behavioral)
- [ ] Narration never claims an institution this simulation doesn't have
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D4.1, D4.2, D2.2
**Files:** `crates/chronicle/src/narrator.rs`
**Estimated scope:** M

### Checkpoint D4
- [ ] Success Criteria 5 and 6 demonstrated
- [ ] Review with human before proceeding to D5

---

## D5 — Naming

#### Task D5.1: Population self-naming
**Description:** A population's default `"Region N Population"` label
is replaced by a self-chosen name once a measurable population-level
communication-complexity threshold (rolling window, same mechanism as
era — no separate dwell-time concept) is crossed. The name is
mechanically derived from the population's own most-used
`communication::SignalId`s — never an English word list or template.
**Acceptance criteria:**
- [ ] No English word list, dictionary, or hardcoded name string exists
      anywhere in the naming path (grep-able negative check, same
      discipline as `communication`'s "no predefined meaning" tests)
- [ ] Two populations with different `SignalRepertoire` usage patterns
      (different world seeds) produce distinguishable names — not the
      same derived name regardless of input (cross-region distinctness
      test, per the plan's named risk)
- [ ] Below the threshold, the population keeps its default label
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D4.1 (reuses the rolling-window mechanism)
**Files:** `crates/chronicle/src/naming.rs`
**Estimated scope:** S

### Checkpoint D5
- [ ] Success Criterion 7 demonstrated
- [ ] Review with human before proceeding to D6

---

## D6 — Digest and Surfacing

#### Task D6.1: `digest` — periodic aggregation
**Description:** `daily`=144 ticks, `weekly`=1,008, `monthly`≈4,320,
`yearly`≈52,560 (per this project's existing 1-tick≈10-minute
convention). Aggregates the narrator's sentences plus event highlights
into one report per period, including era and the population's name
once self-chosen.
**Acceptance criteria:**
- [ ] Digest generation for each of the four periods against a
      synthetic event log produces known expected content (exact-string
      testable per D4.3)
- [ ] Tick-count constants for each period are named constants, not
      magic numbers repeated across call sites
**Verification:**
- [ ] `cargo test -p chronicle`
**Dependencies:** D4.3, D5.1, D2.2
**Files:** `crates/chronicle/src/digest.rs`
**Estimated scope:** S

#### Task D6.2: `observatory-api` chronicle endpoints
**Description:** `GET /regions/:id/chronicle/events`, `GET
/regions/:id/chronicle/digest?period=daily|weekly|monthly|yearly`, `GET
/regions/:id/chronicle/era` — read-only, same pattern as existing
observatory-api endpoints.
**Acceptance criteria:**
- [ ] Each endpoint returns real data from a running region, not a stub
- [ ] An invalid `period` query param is a clean 4xx, not a panic
**Verification:**
- [ ] `cargo test -p observatory-api`
- [ ] Manual check: `curl` each endpoint against a real running cluster
**Dependencies:** D6.1
**Files:** `applications/observatory-api/src/*.rs`
**Estimated scope:** M

#### Task D6.3: `web/observatory` News tab
**Description:** Renders the digest/era/population-name endpoints. Pure
new read view — no new write path, matching every other tab's pattern.
**Acceptance criteria:**
- [ ] News tab renders a real digest fetched from D6.2's endpoints
- [ ] Switching periods (daily/weekly/monthly/yearly) re-fetches and
      re-renders correctly
**Verification:**
- [ ] `cargo test`/frontend test suite as applicable
- [ ] **Manual check in a real browser against a live cluster** — this
      project's standing requirement for UI work (see
      `WorldMapView.svelte`/`ReplayPanel.svelte`'s prior real-browser
      verification this session) — do not report done on unit tests
      alone
**Dependencies:** D6.2
**Files:** `web/observatory/src/components/*.svelte`, `web/observatory/src/App.svelte`
**Estimated scope:** M

### Checkpoint D6
- [ ] Success Criterion 8 demonstrated, including a real-browser check
- [ ] Review with human before proceeding to D7

---

## D7 — Final Review

#### Task D7.1: Architectural review
**Description:** Full code-review pass across every file in
`crates/chronicle` plus its call sites in `region-node`/
`observatory-api`, confirming zero `&mut` access into any simulation-
state type and zero path by which a chronicle-detected event, era,
name, or narration can change simulation behavior (brain reward, action
legality, reproduction, or anything else).
**Acceptance criteria:**
- [ ] Every public function signature in `crates/chronicle` reviewed and
      confirmed `&`-only against simulation types
- [ ] No simulation-layer code (`region-node`, `simulation-core`,
      `motor`, `biology`) reads anything from `crates/chronicle` as an
      input to a decision — chronicle is a one-way sink for telemetry,
      never a source consulted by the simulation
**Verification:**
- [ ] Code review documented (findings + resolution, same format as this
      session's doubt-driven-development pass)
**Dependencies:** D1 through D6 all complete
**Files:** none (review only)
**Estimated scope:** S

### Checkpoint D7 — Spec Complete
- [ ] All 9 Success Criteria from `SPEC-discovery-and-chronicle.md`
      tallied honestly (pass/partial/negative-finding, same discipline
      as `tasks/todo.md`'s Checkpoint B5 tally — no criterion silently
      dropped)
- [ ] `make build && make test && make lint` clean, including ESP32
      cross-compile
- [ ] Human sign-off
