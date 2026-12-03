# Task List: Energy-Capacity Nutrition Model and Real Cooperative Sharing

Spec: `SPEC-energy-and-nutrition.md`. Index in
`tasks/plan-energy-and-nutrition.md`.

---

## E1 — Core Model: `energy_capacity`

#### Task E1.1: Add `energy_capacity` to `BiologicalState`
**Description:** New `0.0..=1.0` field, `1.0` for a founder/newborn.
`energy` is clamped to `min(energy, energy_capacity)` on every write to
either field (both `adjust_energy` and a new `adjust_energy_capacity`).
Postcard schema change — follow `persistence`'s existing additive-field
discipline (see `held_object`'s own doc comment in
`crates/persistence/src/checkpoint.rs` for the exact pattern: bump
schema version or add a versioned conversion, don't silently break old
checkpoints).
**Acceptance criteria:**
- [x] `energy` can never exceed `energy_capacity` after any mutator call
- [x] A founder starts at `energy_capacity == 1.0`
- [x] Checkpoint read/write round-trips correctly (old-format test still
      passes via a versioned conversion, same as `held_object`'s)
**Verification:** `cargo test -p biology -p persistence`
**Dependencies:** None
**Estimated scope:** M

#### Task E1.2: Capacity depletion on sustained hunger
**Description:** Reuses `metabolism::DeficitCurve`'s existing shape
(same `damage_coefficient`/`damage_exponent` pattern), applied to
`energy_capacity` instead of `health`, gated by the same
`starvation_onset_hunger` threshold. This *replaces*
`apply_metabolic_consequences`'s current direct-health-damage
`starved` branch — sustained hunger no longer damages health directly,
it damages the capacity ceiling instead.
**Acceptance criteria:**
- [x] Sustained hunger past onset measurably reduces `energy_capacity`
      over time, not health directly
- [x] `energy_capacity` reaching exactly `0.0` triggers death on that
      tick (via the existing `adjust_energy_capacity`/`is_alive()`
      wiring — reuse the same "any 0.0..=1.0 field reaching its floor
      with a configured kill condition" pattern `health` already uses)
- [x] A fresh placeholder constant for the new curve, documented as
      uncalibrated exactly like every existing one in this file
**Verification:** `cargo test -p biology`
**Dependencies:** E1.1
**Estimated scope:** M

#### Task E1.3: Capacity restoration on `Ingest`
**Description:** A successful `Ingest` restores `energy_capacity`
(capped at `1.0`), proportional to food consumed — alongside (not
instead of) its existing `hunger`/`energy` effects.
**Acceptance criteria:**
- [x] A real `Ingest` with real consumed food measurably raises
      `energy_capacity`, never above `1.0`
**Verification:** `cargo test -p simulation-core`
**Dependencies:** E1.2
**Estimated scope:** S

### Checkpoint E1
- [x] Success Criteria 1, 2 (digest spec) demonstrated
- [ ] Review with human before proceeding to E2

---

## E2 — Rest Restores Energy

#### Task E2.1: `Rest` actively restores `energy` toward `energy_capacity`
**Description:** Replaces `Rest`'s current "just pays reduced passive
drain" behavior with real restoration, capped at `energy_capacity`.
Sheltered (reuse `TerrainType::thermal_buffer_coefficient()`, same
value Task N2.2 already wired) restores fully over a simulated night;
unsheltered restores at a markedly slower, randomized rate (seeded
deterministically, same `splitmix64`-style approach
`food_burns_near_fire` established).
**Acceptance criteria:**
- [x] A real sheltered `Rest` over a full simulated night restores
      `energy` to the individual's current `energy_capacity`
- [x] A real unsheltered `Rest` restores measurably less, within a
      documented random band, never fully
- [x] Restoration is capped at `energy_capacity`, provable against a
      starving individual whose capacity has already shrunk
**Verification:** `cargo test -p simulation-core`
**Dependencies:** E1.1
**Estimated scope:** M

### Checkpoint E2
- [x] Success Criterion 3 demonstrated
- [ ] Review with human before proceeding to E3

---

## E3 — Clean Death Attribution

#### Task E3.1: Remove `Exhaustion` as a direct killer; `energy_capacity == 0` is `Starvation`
**Description:** `chronicle::infer_death_cause` updated: the old
simultaneous-threshold `Unknown` fallback for hunger/energy should
become unreachable through this pathway (no longer both deficits can
be independently fatal — only `energy_capacity` collapsing is).
Decide exactly how `DeathCause::Exhaustion` is kept meaningful (if at
all) per the Plan phase's resolution of this — do not silently delete
the enum variant without checking every narration/frontend call site.
**Acceptance criteria:**
- [ ] A real individual whose `energy_capacity` reaches `0.0` dies with
      `DeathCause::Starvation`, deterministically, no `Unknown` fallback
      reachable through this pathway
- [ ] Every existing `infer_death_cause`/`detect_events` test updated or
      confirmed still meaningful under the new model
**Verification:** `cargo test -p chronicle -p simulation-core -p region-node`
**Dependencies:** E1.2, E2.1
**Estimated scope:** M

### Checkpoint E3
- [ ] Success Criterion 4 demonstrated
- [ ] Review with human before proceeding to E4

---

## E4 — Real Cooperative Sharing

#### Task E4.1: Gathering deposits real surplus into `carried_resources`
**Description:** A successful `Ingest` that yields more than this
individual's own immediate need deposits the real surplus into
`carried_resources` (already exists, already has a transfer mechanic,
never populated in live play — see spec's "Origin" section). Define
"immediate need" as a real, documented rule (e.g. hunger below some
threshold means the rest is surplus) — placeholder, not calibrated,
same discipline as everywhere else.
**Acceptance criteria:**
- [ ] A real `Ingest` beyond immediate need measurably increases
      `carried_resources`
- [ ] An `Ingest` that doesn't exceed immediate need deposits nothing
**Verification:** `cargo test -p simulation-core`
**Dependencies:** E1.3
**Estimated scope:** M

#### Task E4.2: Received `carried_resources` can restore `energy_capacity`
**Description:** Wire a real conversion path: a receiver who has real
`carried_resources` can convert them into `energy_capacity` restoration
(exact trigger — automatic on receipt, or requires a receiver action —
resolved in Plan phase, document the choice).
**Acceptance criteria:**
- [ ] A real `social::transfer_resources` call followed by the
      receiver's real conversion measurably restores their
      `energy_capacity`
- [ ] End-to-end: a real starving individual saved by a real nearby
      individual's real surplus, through a real tick — not asserted by
      inspection
**Verification:** `cargo test -p social -p simulation-core -p region-node`
**Dependencies:** E4.1
**Estimated scope:** M

### Checkpoint E4
- [ ] Success Criterion 5 demonstrated end-to-end
- [ ] Review with human before proceeding to E5

---

## E5 — Final Review and Live Measurement

#### Task E5.1: Architectural review
**Description:** Same discipline as every other spec this session —
confirm no new `ActionKind`, no chronicle feedback loop introduced,
`social::transfer_resources`'s conservation proof untouched.
**Acceptance criteria:**
- [ ] Every claim verified by direct inspection
**Verification:** Code review documented
**Dependencies:** E1-E4 complete
**Estimated scope:** S

#### Task E5.2: Re-measure `Unknown` death fraction
**Description:** Re-run the same kind of long live cluster run this
project already ran this session; compare `Unknown`-death fraction
before/after.
**Acceptance criteria:**
- [ ] Success Criterion 6 measured, not assumed
**Verification:** Live cluster run + chronicle events inspection
**Dependencies:** E5.1
**Estimated scope:** S

### Checkpoint E5 — Spec Complete
- [ ] All 6 Success Criteria from `SPEC-energy-and-nutrition.md` tallied
      honestly
- [ ] `make build && make test && make lint` clean
- [ ] Human sign-off
