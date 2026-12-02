# Task List: Thermal, Shelter, Fire, Cooking, Preservation

Index in `tasks/plan-thermal-and-shelter.md`. Spec:
`SPEC-thermal-and-shelter.md`.

---

## T1 — Thermal Regulation Foundation

#### Task T1.1: `apply_thermal_consequences` in `crates/biology`
**Description:** Mirror `apply_metabolic_consequences`'s exact shape:
two independent deficit curves (too-cold, too-hot), each with its own
onset point (distance from the ideal midpoint `0.5`), zero damage below
onset, continuous acceleration above it.
**Acceptance criteria:**
- [ ] Zero damage at or below each onset point (two dedicated tests,
      one per direction)
- [ ] Damage accelerates nonlinearly past onset (same test shape as
      `damage_accelerates_nonlinearly_with_deficit_depth`)
- [ ] `temperature` never leaves `0.0..=1.0` under sustained extremes
**Verification:**
- [ ] `cargo test -p biology`
**Dependencies:** None (extends existing `biology` crate)
**Files:** `crates/biology/src/{lib,thermal}.rs` (new file optional,
your call — `metabolism.rs` is its own file, matching that precedent
is probably right)
**Estimated scope:** M

#### Task T1.2: `TerrainType::thermal_buffer_coefficient()`
**Description:** A pure function of the existing `TerrainType` enum —
no new field, no new variant. Dense-cover terrain (`Forest`) buffers
temperature swings better than open terrain (`Grassland`/`Desert`/
`Ice`).
**Acceptance criteria:**
- [ ] Every `TerrainType` variant has a defined coefficient (exhaustive
      match, no wildcard — same discipline as `chronicle::Era`'s
      classifier)
- [ ] At least one terrain is measurably more buffered than another
**Verification:**
- [ ] `cargo test -p geography`
**Dependencies:** None
**Files:** `crates/geography/src/terrain.rs`
**Estimated scope:** S

#### Task T1.3: Live wiring — real ambient drift + consequences
**Description:** Each tick, drift a real individual's
`BiologicalState.temperature` toward their current tile's real
`geography::Tile.temperature`, modulated by `thermal_buffer_coefficient`,
then call `apply_thermal_consequences`. Same two-phase shape
(drift/drain, then consequence-check) the existing metabolic coupling
already has.
**Acceptance criteria:**
- [ ] A real individual on harsh terrain (e.g. `Ice`) with no fire
      nearby drifts toward a cold ambient and eventually takes real
      thermal damage, proven against real `RegionRuntime`/
      `advance_individual_one_tick`
- [ ] A real individual on well-buffered terrain drifts more slowly
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node`
**Dependencies:** T1.1, T1.2
**Files:** `crates/simulation-core/src/lib.rs`
**Estimated scope:** M

### Checkpoint T1
- [ ] Success Criteria 1 and 2 demonstrated end-to-end
- [ ] `make build && make test && make lint` clean
- [ ] Review with human before proceeding to T2

---

## T2 — Wood Placement and Fire

#### Task T2.1: Real `Wood` placement
**Description:** `ecology::ResourceKind::Wood` is declared but never
placed by `foraging_kinds_for` — confirmed by inspection. Place it for
real, reusing the same placement-probability machinery (primarily
`Forest`, your call on secondary terrain).
**Acceptance criteria:**
- [ ] `Wood` is genuinely placeable and gatherable via the existing
      `Ingest`-adjacent or `Grasp`-adjacent path (resolve: is Wood
      *food* (via `ForagingGrid`, like every other `ResourceKind`) or
      a *raw material* (via `RawMaterialGrid`, like loose rocks)? Check
      `ResourceKind`'s existing semantics before deciding — it's
      currently declared alongside food kinds in the same enum, but
      its real-world role here is fuel, not nutrition)
**Verification:**
- [ ] `cargo test -p ecology`
**Dependencies:** None
**Files:** `crates/ecology/src/foraging.rs` or `raw_materials.rs`,
depending on the resolution above
**Estimated scope:** S

#### Task T2.2: `ecology::FireGrid`
**Description:** Sibling to `RawMaterialGrid` — discrete,
bounded-duration, fuel-consuming lit-fire entities at specific tile
coordinates. Not placed at world-gen; created during play by ignition
(T2.3).
**Acceptance criteria:**
- [ ] A fire has remaining fuel/duration that decreases over time and
      eventually extinguishes
- [ ] A fire has a real heat-radius/local-ambient-override effect
      queryable by position
**Verification:**
- [ ] `cargo test -p ecology`
**Dependencies:** None (can run in parallel with T2.1)
**Files:** `crates/ecology/src/fire.rs` (new)
**Estimated scope:** M

#### Task T2.3: Ignition wiring + fire's thermal effect
**Description:** Extend `Manipulate`'s real consequence (already wired
in `SPEC-discovery-and-chronicle.md`'s Task D1.3) so that holding
enough `Wood` plus the right combinable partner produces a real
`FireGrid` entry at the individual's position. Wire fire's local
ambient override into T1.3's thermal drift calculation.
**Acceptance criteria:**
- [ ] A real individual can ignite a fire via `Grasp`+`Manipulate` on
      real `Wood` — no new `ActionKind`
- [ ] A real individual standing near a lit fire experiences measurably
      reduced thermal drift/damage versus no fire nearby, proven
      end-to-end against real `RegionRuntime` state
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node -p ecology`
**Dependencies:** T1.3, T2.1, T2.2
**Files:** `crates/simulation-core/src/lib.rs`
**Estimated scope:** L (if this lands as L+, consider splitting
ignition-trigger-design from thermal-effect-wiring into two tasks,
same pattern `SPEC-discovery-and-chronicle.md`'s D1 phase used when a
task turned out bigger than expected)

### Checkpoint T2
- [ ] Success Criteria 3, 4, 5 demonstrated end-to-end
- [ ] Review with human before proceeding to T3

---

## T3 — Cooking and Preservation

#### Task T3.1: Investigate preservation's real prerequisite
**Description:** Per the spec's Open Question — does preservation
need a new spoilage/decay mechanic? Check `ecology::ResourcePool` and
`biology::BiologicalState.carried_resources` directly: neither models
decay over time today. Resolve scope before building anything.
**Acceptance criteria:**
- [ ] A clear, documented answer: either "preservation extends X, which
      requires new mechanic Y — surfaced to the user before building,
      per the spec's ask-first Boundary" or "preservation can be
      honestly modeled without any new decay concept, here's how"
**Verification:** None (investigation-only task)
**Dependencies:** None (can start any time, informs T3.2/T3.3)
**Files:** None (or a short findings note in this file)
**Estimated scope:** XS

#### Task T3.2: Cooking's real mechanical effect
**Description:** Fire-proximity-gated transform improving a hunted/
gathered item's energy value or reducing a tool-use penalty — exact
mechanism is Plan-phase/T3.1-informed.
**Acceptance criteria:**
- [ ] A real, tested mechanical difference between cooked and
      uncooked consumption of the same item
**Verification:**
- [ ] `cargo test -p simulation-core`
**Dependencies:** T2.3, T3.1
**Files:** `crates/simulation-core/src/lib.rs`
**Estimated scope:** M

#### Task T3.3: Preservation's real mechanical effect
**Description:** Shape depends entirely on T3.1's resolution — do not
start until that investigation is resolved and (if it surfaces a new
decay mechanic) explicitly confirmed with the user.
**Acceptance criteria:** TBD pending T3.1
**Verification:** TBD pending T3.1
**Dependencies:** T3.1, T2.3
**Files:** TBD pending T3.1
**Estimated scope:** M (could grow — see T3.1's own risk note)

### Checkpoint T3
- [ ] Success Criterion 6 demonstrated for both effects
- [ ] Review with human before proceeding to T4

---

## T4 — Final Review

#### Task T4.1: Architectural review
**Description:** Confirm no new `ActionKind`, no new `TerrainType`, and
no `BiologicalState`/`Tile` field beyond the two that already existed
before this spec (`temperature` on both).
**Acceptance criteria:**
- [ ] Every claim verified by direct inspection, not trusted from
      prior task self-reports (same discipline as
      `SPEC-discovery-and-chronicle.md`'s D7.1)
**Verification:**
- [ ] Code review documented
**Dependencies:** T1 through T3 all complete
**Files:** none (review only)
**Estimated scope:** S

### Checkpoint T4 — Spec Complete
- [ ] All 7 Success Criteria from `SPEC-thermal-and-shelter.md` tallied
      honestly
- [ ] `make build && make test && make lint` clean, including ESP32
      cross-compile
- [ ] Human sign-off
