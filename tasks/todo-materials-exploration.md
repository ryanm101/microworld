# Task List: Materials, Objects, and Exploration

Index in `tasks/plan-materials-exploration.md`. Spec:
`SPEC-materials-exploration.md`.

---

## M1 — Material Properties & Core Interactions (this pass)

#### Task M1.1: `MaterialProperties` struct + validation — **DONE**
**Description:** mass/volume/density/hardness/sharpness/buoyancy/
durability per the spec's Code Style block; bounded, no NaN/negative.
**Acceptance criteria:**
- [x] Constructing with a negative mass/volume/hardness/sharpness/
      durability is rejected (`Result`, not silently clamped)
- [x] `density` derived from mass/volume is consistent
**Verification:** `cargo test -p materials -- properties` (5 passing:
1 happy path, 4 negative/NaN-rejection cases)
**Dependencies:** None
**Files:** `crates/materials/src/properties.rs`
**Estimated scope:** S

#### Task M1.2: `combine()` — **DONE**
**Description:** derive resulting properties from two input objects'
properties: mass/volume additive (conserved), density re-derived,
hardness/sharpness take the max of inputs, durability takes the min
(weakest link), buoyancy is volume-weighted.
**Acceptance criteria:**
- [x] Combined mass/volume exactly equals the sum of inputs
- [x] Combining a zero-volume object doesn't divide by zero (explicit
      handling, tested) — note: `MaterialProperties::new` already
      rejects zero/negative volume at construction, so this guard in
      `combine` is defense-in-depth, not a reachable path in practice;
      tested anyway since the function's own contract shouldn't rely on
      callers always going through the constructor
- [x] Combining with a near-zero-durability input never produces a
      negative or NaN durability on the result
**Verification:** `cargo test -p materials -- combine` (5 passing)
**Dependencies:** M1.1
**Files:** `crates/materials/src/interactions.rs`
**Estimated scope:** M

#### Task M1.3: `separate()` — **DONE**
**Description:** split an object into two proportional parts by a
fraction in `(0,1)`; intensive properties (density/hardness/sharpness/
buoyancy/durability) preserved on both parts, extensive properties
(mass/volume) split by the fraction.
**Acceptance criteria:**
- [x] A fraction outside `(0,1)` (including exactly 0, 1, negative,
      `NaN`) is rejected, not silently clamped
- [x] The two parts' mass/volume sum back to the original (conservation)
**Verification:** `cargo test -p materials -- separate` (3 passing)
**Dependencies:** M1.1
**Files:** `crates/materials/src/interactions.rs`
**Estimated scope:** S

### Checkpoint M1 — DONE
- [x] Objects have material properties; combine/separate obey the
      defined rules; invalid inputs rejected (13 tests passing,
      `cargo fmt --check` / `clippy -D warnings` clean)
- [x] `docs/mechanics/materials.md` written
- [x] Review before M2 — done

---

## M2 — Discovery Pathway — **DONE**
- [x] M2.1 Wired `materials::processing::effort_multiplier` into a real
      biological consequence: `biology::processing::apply_processing_cost`
      deducts less energy when a sharper tool is passed, proven by
      comparing `BiologicalState::energy()` after (not just the
      multiplier in isolation) — Success Criterion 2 satisfied, with
      the explicit scope boundary that no inventory/brain-choice wiring
      exists yet (documented in `docs/mechanics/materials.md`).
      (`crates/materials/src/processing.rs`, 4 tests;
      `crates/biology/src/processing.rs`, 4 tests)
- [ ] M2.2 `apply_force`/`heat_transfer`/`attach`/`detach` — still not
      built; no mechanic currently needs them, deferred per this
      project's "don't model speculatively" convention

## M3 — Maritime Exploration — **DONE**
- [x] M3.1 `exploration::buoyancy` — `max_supported_load` derives
      capacity from `volume * buoyancy * displacement_constant - mass`,
      clamped at zero (5 tests)
- [x] M3.2 `exploration::transit` — `MaritimeTransit::embark` gates on
      buoyant capacity vs. traveler mass (rejects insufficient
      buoyancy); `advance(speed)` requires repeated calls to arrive, no
      instant-arrival path; serializable for checkpoint survival
      (4 tests). Biological drives during transit are explicitly the
      caller's tick loop's job, not duplicated here — documented in
      `docs/mechanics/exploration.md`.

### Checkpoint M3 (= spec done) — **DONE, with one documented scope note**
- [x] Criterion 1 (properties + combine/separate) — pass (M1)
- [x] Criterion 2 (discovery pathway) — pass (M2), scoped: physical law
      is real and tested; brain/inventory-driven invocation is deferred
- [x] Criterion 3 (buoyant combinations support weight per displacement)
      — pass (M3.1)
- [x] Criterion 4 (biological drives continue at sea, no free travel) —
      pass structurally: `advance` cannot skip to arrival, and the
      module explicitly delegates drives to `crates/biology` rather
      than suspending them
- [x] Criterion 5 (uninhabited island can stay undiscovered) — holds by
      construction: nothing in this project auto-discovers regions or
      auto-grants transit; not a new mechanic to build, a property that
      falls out of not having built an auto-discovery mechanic
- [x] Criterion 6 (knowledge can be lost) — holds by construction via
      `SPEC-survival-learning.md`'s existing no-acquired-inheritance
      rule (Phase B); this spec doesn't need to reimplement it, only
      not violate it, which it doesn't (no new inheritance path added)
- [ ] Full `cargo test --workspace` + `cargo clippy --workspace -D
      warnings` re-run by the coordinator after merging with concurrent
      tracks — recommended before treating this as unconditionally closed
