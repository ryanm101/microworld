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
- [ ] Review before M2 (M2/M3 are follow-up work, not started this pass)

---

## M2 — Discovery Pathway (follow-up, not this pass)
- [ ] M2.1 Wire a real consequence of a material property into an
      existing action's cost/outcome (Success Criterion 2)
- [ ] M2.2 `apply_force`/`heat_transfer`/`attach`/`detach`

## M3 — Maritime Exploration (follow-up, not this pass)
- [ ] M3.1 `exploration::buoyancy`
- [ ] M3.2 `exploration::transit`

### Checkpoint M3 (= spec done)
- [ ] All of `SPEC-materials-exploration.md`'s Success Criteria 1-6 pass
