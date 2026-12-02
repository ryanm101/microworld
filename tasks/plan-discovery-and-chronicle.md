# Implementation Plan: Genesis — Discovery and Chronicle

Covers `SPEC-discovery-and-chronicle.md`. Tracked separately from the
master `tasks/plan.md`/`tasks/todo.md` (Phase A/B, already complete),
following the same separate-track convention already used for
`SPEC-communication-social.md` (`tasks/plan-communication-social.md`/
`tasks/todo-communication-social.md`).

## Overview

Close two real gaps found by inspection (tools have zero bearing on
hunting; `materials`'s real physics is never called), then add a
strictly read-only observability layer (`chronicle`) that detects
milestones, classifies era from resource-usage composition, narrates
population social dynamics in plain English, lets a population
self-name, and aggregates all of it into a periodic digest surfaced via
`observatory-api`/`web/observatory`.

## Architecture Decisions

- **Two independently-testable halves.** Discovery mechanics (D1) touch
  the live simulation tick loop and change real outcomes; chronicle (D2+)
  is strictly observational and can be built/tested against synthetic
  data without a running simulation. D1 should land and be verified
  first — chronicle's event detection needs D1's real events to detect
  something meaningful, not a placeholder.
- **Vertical slices within each half**, per `materials`/`Manipulate`'s
  existing "field exists, nothing calls it" pattern: each task wires one
  more real consequence rather than building all scaffolding first.
- **`crates/chronicle` enforces its own read-only boundary by type
  signature** (takes `&`, never `&mut`, to any simulation-state type) —
  this is checked in D2.1 before any detection logic is written, so the
  constraint can't be violated by a later task without a visible API
  change.
- **Fire/thermal/shelter/cooking/preservation are explicitly out of
  scope** — deferred to a sibling spec per explicit user decision. No
  task below touches `BiologicalState.temperature` or `geography::Tile`'s
  ambient temperature field.

## Task List

Tasks recorded in full in `tasks/todo-discovery-and-chronicle.md`.

### Phase D1: Tool Physics Foundation (Success Criteria 1, 2)
- [ ] D1.1 `ecology::ResourceKind::Carrion` + raw-material object placement
- [ ] D1.2 Held-object state + real `Grasp`/`Release` consequence
- [ ] D1.3 `Manipulate` → `materials::interactions::combine`/`separate`
- [ ] D1.4 Tool-gated `Ingest` (hard-fail live hunted kinds; Carrion exempt)

**Checkpoint D1:** real tests prove SC1+SC2; `cargo test -p ecology -p
motor -p simulation-core -p region-node` green.

### Phase D2: Chronicle Foundation (Success Criterion 3)
- [ ] D2.1 `crates/chronicle` scaffolding, `Event` enum, bounded log,
      architectural read-only test
- [ ] D2.2 Real event detection (tool-assisted hunt, scavenged carrion,
      craft, deaths-by-cause, signal/outcome-association threshold)

**Checkpoint D2:** SC3 proven against real `region-node` state, not
synthetic fixtures only.

### Phase D3: Cultivation Detection (Success Criterion 4)
- [ ] D3.1 `SustainableHarvestObserved` detection from `ForagingGrid`
      revisit/non-depletion pattern

**Checkpoint D3:** SC4 proven; confirms zero new simulation mechanics
were added for it (code-review check, not just a test).

### Phase D4: Era, Character, and the Observer (Success Criteria 5, 6)
- [ ] D4.1 `EraClassifier` — rolling-window resource-usage composition
- [ ] D4.2 `character` — cooperation/inequality metrics from existing
      `social`/`biology` data
- [ ] D4.3 `narrator` — templates era+character+events into English

**Checkpoint D4:** SC5+SC6 proven; narrator output is exact-string
testable (template-only, no LLM this pass).

### Phase D5: Naming (Success Criterion 6/7 cross-ref — population name)
- [ ] D5.1 Population self-naming from `communication::SignalRepertoire`
      usage, gated on a rolling-window communication-complexity threshold

**Checkpoint D5:** SC7 proven; a dedicated test proves no English word
list exists anywhere in the naming path.

### Phase D6: Digest and Surfacing (Success Criterion 8)
- [ ] D6.1 `digest` — daily/weekly/monthly/yearly aggregation
- [ ] D6.2 `observatory-api` chronicle endpoints (events/digest/era)
- [ ] D6.3 `web/observatory` News tab

**Checkpoint D6:** SC8 proven; News tab manually verified in a real
browser against a live cluster, per this project's UI-verification
standard — not just unit-tested.

### Phase D7: Final Review (Success Criterion 9)
- [ ] D7.1 Architectural review: zero `&mut` from `crates/chronicle` into
      any simulation-state type; zero path by which chronicle output can
      change simulation behavior

**Checkpoint D7 (spec done):** honest tally of all 9 Success Criteria,
human sign-off.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Hard-fail tool-gating makes early-game survival too harsh (everyone starves before finding a raw material) | Medium | `Carrion` is the safety valve by design; if real runs still show mass starvation, that's a `placement_probability`/`raw-material density` calibration question (Open Question in the spec), not a reason to soften the hard-fail rule itself |
| `character`'s inequality/cooperation metrics produce a degenerate label (e.g. always `Stratified` because resource transfer is rare in practice) | Medium | D4.2 ships with a real-data calibration pass before D4.3's narrator locks in label thresholds — same discipline as this session's `DEFAULT_TICKS` recalibration |
| Chronicle's read-only boundary is violated accidentally by a later task reaching for a convenient `&mut` | High | D2.1's architectural test runs from the start, before any detection logic exists, so a violation fails immediately, not at final review |
| Naming's "most-used SignalId" derivation produces indistinguishable names across regions (e.g. every population's top signal is the founder-default-biased one) | Low | D5.1's test suite includes a cross-region distinctness check seeded from different world seeds, not just "a name was produced" |

## Open Questions

Carried from `SPEC-discovery-and-chronicle.md`'s own Open Questions —
not re-litigated here:
- Exact held-object struct placement (resolve at D1.2 start)
- Raw-material placement density (resolve at D1.1 start)
- Confidence-threshold/rolling-window calibration values (resolve at
  D4.1/D5.1, against real measured distributions, not guessed numbers)
- Simulated informal leadership (deferred, future slice — not in this
  plan at all)
- Nature-as-a-region (deferred, future sibling spec — not in this plan)
- LLM-backed Observer enrichment (deferred, future slice — D4.3 ships
  template-only)
- Fire/thermal/shelter/cooking/preservation (deferred, future sibling
  spec — not in this plan)
