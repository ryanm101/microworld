# Implementation Plan: Genesis — Thermal, Shelter, Fire, Cooking, Preservation

Covers `SPEC-thermal-and-shelter.md`. Tracked as its own track, same
convention as `SPEC-discovery-and-chronicle.md`'s plan/todo pair.

## Overview

Wire two already-real, already-dormant fields
(`biology::BiologicalState.temperature`, `geography::Tile.temperature`)
together into a real survival pressure, add terrain-based "found"
shelter as a buffering coefficient, place the already-declared but
never-placed `ecology::ResourceKind::Wood`, and build the one genuinely
new mechanic — fire, ignited via the existing `Manipulate` primitive,
no new `ActionKind` — which then becomes the real precondition for
cooking and preservation.

## Architecture Decisions

- Thermal consequences mirror `apply_metabolic_consequences`'s exact
  shape (two independent deficit curves, onset points) rather than
  inventing a new damage model — one pattern in the codebase, not two.
- Shelter is a pure function of existing `TerrainType` (no new field,
  no new terrain type) — "found," not "built," this spec.
- Fire rides on `Manipulate` (no new `ActionKind`), and is a runtime-
  created `FireGrid` entity (not placed at world-gen like food/raw
  materials), since fires are things individuals start during play.
- Cooking/preservation are gated on fire proximity; preservation's
  exact mechanism depends on resolving whether a spoilage/decay concept
  needs to be added first (see spec's Open Questions) — investigate
  before building, don't force a mechanic that isn't needed.

## Task List

Tasks recorded in full in `tasks/todo-thermal-and-shelter.md`.

### Phase T1: Thermal Regulation Foundation (Success Criteria 1, 2)
- [ ] T1.1 `apply_thermal_consequences` in `crates/biology` (mirrors
      `apply_metabolic_consequences`)
- [ ] T1.2 `TerrainType::thermal_buffer_coefficient()` in
      `crates/geography`
- [ ] T1.3 Wire real per-tick ambient drift + consequences into
      `simulation-core`/`region-node`'s live tick loop

**Checkpoint T1:** real end-to-end test — an individual on harsh
terrain with no fire nearby takes real thermal damage over time.

### Phase T2: Wood Placement and Fire (Success Criteria 3, 4, 5)
- [ ] T2.1 Real `Wood` placement in `ecology::foraging_kinds_for`
- [ ] T2.2 `ecology::FireGrid` (sibling to `RawMaterialGrid`) — discrete,
      bounded-duration, fuel-consuming lit-fire entities
- [ ] T2.3 `Manipulate`-driven ignition + live wiring + fire's real
      thermal-buffering effect on nearby individuals

**Checkpoint T2:** real end-to-end test — an individual near a real,
`Manipulate`-lit fire experiences measurably reduced thermal drift/
damage versus the same individual with no fire nearby.

### Phase T3: Cooking and Preservation (Success Criterion 6)
- [ ] T3.1 Investigate: does preservation require a new spoilage/decay
      mechanic? Resolve per the spec's Open Question before building —
      if yes, surface to the user before proceeding (an "ask first"
      item per the spec's Boundaries), don't build around it silently.
- [ ] T3.2 Cooking's real mechanical effect (fire-proximity-gated)
- [ ] T3.3 Preservation's real mechanical effect (fire-proximity-gated,
      shape depends on T3.1's resolution)

**Checkpoint T3:** real end-to-end tests for both effects.

### Phase T4: Final Review (Success Criterion 7)
- [ ] T4.1 Architectural review: no new `ActionKind`, no new
      `TerrainType`, no `BiologicalState`/`Tile` field beyond the two
      that already existed

**Checkpoint T4 (spec done):** honest tally of all 7 Success Criteria.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Thermal damage stacks with starvation/exhaustion to make survival unreasonably harsh | Medium | Calibrate onset points/curves independently against real runs, same discipline as the existing `MetabolicConfig` calibration — don't guess-and-ship |
| Fire's ignition trigger is either too easy (trivial every time) or practically undiscoverable by any real brain (same "food/energy gap" class of risk `SPEC-discovery-and-chronicle.md` already hit with tool-gated hunting) | Medium | Watch for this explicitly in T2.3's end-to-end test against a real population, not just a scripted single-individual test; if founders never discover it, that's a named finding, not a silent failure |
| Preservation forces a decay mechanic that ends up a bigger change than intended | Medium | T3.1 is a dedicated investigation task before any implementation — resolve scope before writing code |

## Open Questions

Carried from `SPEC-thermal-and-shelter.md`'s own Open Questions — not
re-litigated here: exact ignition trigger, thermal-buffer coefficient
values, preservation's decay-mechanic question, built shelter (deferred
entirely), chronicle reporting (deferred follow-up task).
