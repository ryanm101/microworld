# Spec: Genesis — Thermal Regulation, Shelter, Fire, and Food Preparation

Depends on `SPEC-survival-learning.md` (senses/motor/biology foundation)
and `SPEC-discovery-and-chronicle.md` (tool-gated hunting, held-object
slot, `Manipulate`/`materials::interactions` wiring, `chronicle` crate
for reporting new events — this spec reuses all three rather than
re-deriving them). Status: **not started** — deferred from
`SPEC-discovery-and-chronicle.md`'s Open Questions, now picked up.

This spec exists because, like the two real gaps `SPEC-discovery-and-
chronicle.md` found by inspection, there are two more here: (1)
`biology::BiologicalState.temperature: f32` already exists — a real,
guarded field with `adjust_temperature`, defaulting to `0.5` (the
"ideal midpoint") — but nothing in any tick loop ever calls
`adjust_temperature`, and there is no `apply_thermal_consequences`
(the hypothermia/hyperthermia analogue of the existing
`apply_metabolic_consequences`). (2) `geography::Tile.temperature: f32`
already exists too — a real, public, per-tile ambient value from the
same noise field that already drives `Ice`/`Desert` terrain
classification — but nothing reads it as an environmental pressure on
an individual. Both fields are fully formed; nothing connects them.
This is the same "two matched pieces exist, nothing wires them
together" pattern `SPEC-discovery-and-chronicle.md` found three times
over (`materials`/`Manipulate`, `BiologicalState.temperature`/
`Tile.temperature`, `ResourceKind::Wood`/anywhere that places or
burns it) — not a new field, a wiring gap, and therefore **not**
blocked by any "ask first: new `BiologicalState` field" boundary.

## Objective

Four related mechanics, built in dependency order within this one
spec (not split further, since fire is the enabling technology for
the latter two):

1. **Thermal regulation (simulation layer):** ambient temperature
   becomes a real survival pressure — body temperature drifts toward
   the local tile's ambient value each tick, and sustained extreme
   deviation causes health damage via a new `apply_thermal_consequences`,
   architecturally identical to the existing starvation/exhaustion
   coupling. No guaranteed death from cold/heat is scripted; it falls
   out of the same curve-based deficit model `MetabolicConfig` already
   uses.

2. **Shelter (simulation layer, found not built, this spec):** certain
   terrain types dampen the rate of drift toward a harsh ambient value
   (dense cover like `Forest` buffers temperature swings better than
   open `Grassland`/`Desert`/`Ice`) — a real, terrain-intrinsic
   property, not a new terrain type (per the existing "ask first: new
   terrain type" boundary) and not a scripted "shelter bonus," just a
   per-terrain thermal-buffering coefficient alongside the terrain
   types that already exist. **Built shelter** (an individual
   constructing a persistent structure) is explicitly **not** designed
   here — see Open Questions; this phase is "finding" shelter by
   moving to better terrain, matching the user's own framing.

3. **Fire (simulation layer, the real new mechanic):** `ResourceKind::
   Wood` already exists in `ecology::ResourceKind` but is never placed
   by `foraging_kinds_for` or consumed anywhere — confirmed by
   inspection, not assumed. This spec places it for real (on `Forest`
   primarily) and adds the actual missing piece: an individual holding
   enough gathered `Wood` can, via the existing `Manipulate` primitive
   (no new `ActionKind` — same "no new high-level action" discipline
   as `SPEC-discovery-and-chronicle.md`), produce a new environmental
   entity — a lit fire at their current position — that raises the
   effective local ambient temperature for anyone nearby for a bounded
   duration, consuming its fuel over time. Discovery of *how* to start
   one must remain emergent (no `IGNITE`/`START_FIRE` action), per the
   project's standing "skills emerge from senses+motor, never granted"
   principle — see Boundaries.

4. **Cooking and preservation (simulation layer, depends on fire):**
   a lit fire is also a real precondition for two further effects on
   nearby food: cooking (a one-time transform improving a hunted/
   gathered item's energy value or reducing a tool-use penalty) and
   preservation (reducing a stored/carried item's spoilage rate — note
   `ecology`/`biology` have **no spoilage/decay-of-carried-resources
   concept at all today**; if that turns out to be a real gap requiring
   its own new mechanic, this spec names it honestly as a prerequisite
   rather than silently skipping preservation — see Open Questions).

**Deliberately out of scope, same spec-boundary discipline as
`SPEC-discovery-and-chronicle.md`:** chronicle reporting on any of this
(new `Event` variants like `ShelterFound`/`FireLit`/`FoodCooked` are a
natural, cheap follow-up once these mechanics are real — a few new
`chronicle::Event` variants and detection clauses, not a new crate —
but adding them is explicitly a follow-up task after this spec's
simulation-layer mechanics land, not bundled into this document's
Success Criteria); built/constructed shelter; any new `TerrainType` or
`ResourceKind` beyond placing the already-declared `Wood`.

## Tech Stack

Same Rust workspace. No new crates — this spec extends `crates/biology`
(thermal consequences), `crates/geography` (per-terrain thermal-buffer
coefficient), `crates/ecology` (`Wood` placement, a new `FireGrid`
sibling to `RawMaterialGrid`), and `crates/simulation-core`/
`applications/region-node` (live wiring), following the exact crate-
boundary and wiring patterns `SPEC-discovery-and-chronicle.md` already
established and proved out.

## Project Structure

```
crates/
  biology/
    (extends, no new file needed — or a new thermal.rs mirroring
     metabolism.rs's shape, your call at Plan time):
    apply_thermal_consequences(&mut BiologicalState, ambient: f32,
      &ThermalConfig) — mirrors apply_metabolic_consequences exactly:
      independent deficit curves for too-cold/too-hot, onset points,
      zero damage below onset, continuous acceleration above it.
    A new tick-loop responsibility: drift `temperature` toward
    `ambient` each tick BEFORE checking consequences (a real physical
    process — body temperature doesn't teleport to ambient, it moves
    toward it at some rate), then apply_thermal_consequences checks
    how far from the *ideal* (0.5), not from ambient, the current
    value has drifted — same two-phase shape metabolism already has
    (drift/drain, then consequence-check).
  geography/
    TerrainType gains a thermal_buffer_coefficient() method (or a
    lookup, your call) — a per-terrain multiplier on drift rate
    toward ambient (lower = more buffered/sheltering). No new variant,
    no new field on Tile — purely a function of the existing enum,
    same shape as TerrainType::is_passable().
  ecology/
    foraging_kinds_for gains real Wood placement (Forest primarily,
    maybe Highland) — the same placement-probability machinery, no
    second system.
    fire.rs (new, sibling to raw_materials.rs): FireGrid — discrete,
    bounded-duration lit-fire entities at specific tile coordinates,
    each with remaining fuel/duration, generated by real Manipulate-
    driven ignition (not placed at world-gen like food/raw materials —
    fires are created during play, not seeded at the start).
simulation-core/
  (wiring only, same shape as D1's Grasp/Release/Manipulate wiring):
  real per-tick ambient lookup + drift + apply_thermal_consequences;
  Manipulate's real consequence extended so that holding enough Wood
  plus the right adjacent/held combination can ignite a FireGrid entry
  (exact trigger condition — e.g., a sufficiently dry/combustible
  material combined via existing combine semantics — is a Plan-phase
  design decision, not fixed here, consistent with how D1.4's exact
  qualifying-tool threshold was left to Plan phase);
  nearby-fire lookup feeding an effective ambient override.
```

## Code Style

Same conventions already established: no new `ActionKind` (fire
ignition rides on `Manipulate`, exactly like craft-via-combine did);
`FireGrid` entries hold physical facts only (position, remaining
fuel/duration, heat radius) — never a semantic "this individual
discovered fire" flag; thermal/shelter/fire mechanics are governed by
the same "the world decides legality/consequence, never the brain"
rule `motor::evaluate_action_with` already enforces for everything
else.

## Testing Strategy

- Unit: `apply_thermal_consequences` mirrors every one of
  `apply_metabolic_consequences`'s existing test shapes (onset
  boundary, zero damage below it, accelerating curve above it, both
  directions — too cold and too hot independently) — reuse that
  module's test *names* as a template, don't invent a different shape
  for symmetry's sake.
- Integration: a real individual on `Ice` terrain with no fire nearby
  drifts toward a cold ambient and eventually takes thermal damage; the
  same individual standing next to a real, `Manipulate`-lit fire does
  not (or takes measurably less) — proven against real `RegionRuntime`/
  `advance_individual_one_tick`, not a synthetic fixture only, same bar
  `SPEC-discovery-and-chronicle.md`'s Checkpoint D1 held itself to.
- Property-based: `temperature` never leaves `0.0..=1.0` under
  sustained extreme ambient drift (same discipline as every other
  bounded vital in this project).

## Boundaries

- **Always:** keep fire-ignition a consequence of `Manipulate` (no new
  `ActionKind`); keep `apply_thermal_consequences` architecturally
  identical in shape to `apply_metabolic_consequences` (two independent
  curves, onset points, zero-below-onset) so the codebase has one
  deficit-damage pattern, not two divergent ones.
- **Ask first:** any new `TerrainType` or `ResourceKind` beyond placing
  the already-declared `Wood`; any new field on `geography::Tile`
  (the thermal-buffer coefficient must be a pure function of the
  existing `TerrainType` enum, not a new per-tile field); built/
  constructed shelter (a genuinely bigger mechanic — a real follow-up,
  not this spec); a carried-resource spoilage/decay mechanic if
  preservation turns out to need one (see Open Questions) — that's a
  cross-cutting change to `ecology`/`biology` beyond this spec's
  original scope and should be surfaced before being built, not
  silently added.
- **Never:** implement `IGNITE`/`START_FIRE`/`BUILD_SHELTER`/`COOK`/
  `PRESERVE` as high-level actions — discovery of fire-starting,
  shelter-seeking, cooking, and preservation must all emerge from
  existing senses+motor primitives (`Move` toward better terrain,
  `Grasp`+`Manipulate` on real `Wood`/combinable objects), never
  granted or scripted; guarantee fire discovery occurs by a fixed tick
  count; auto-grant "knowledge" of any of these mechanics to a founder
  or newborn.

## Success Criteria

1. Body temperature drifts toward real per-tile ambient temperature
   each tick (`geography::Tile.temperature`, already generated,
   already real), at a rate modulated by terrain's thermal-buffer
   coefficient.
2. Sustained extreme deviation from the ideal midpoint (`0.5`) causes
   real health damage via `apply_thermal_consequences`, architecturally
   identical in shape to the existing `apply_metabolic_consequences` —
   zero damage below onset, continuous acceleration above it, both
   too-cold and too-hot directions independently tested.
3. `ResourceKind::Wood` is genuinely placed on terrain (confirmed
   previously undiscovered gap) via the existing placement-probability
   machinery — no second system.
4. An individual can, via `Grasp`+`Manipulate` on real `Wood` (and
   whatever combinable partner the Plan phase settles on), produce a
   real `FireGrid` entry at their position — observable, bounded-
   duration, fuel-consuming — with no new `ActionKind`.
5. A real individual standing near a lit fire experiences measurably
   reduced thermal drift/damage compared to the same individual with
   no fire nearby, proven end-to-end against real `RegionRuntime`
   state, not a synthetic fixture only.
6. Cooking and preservation each have a real, tested mechanical effect
   tied to proximity to a lit fire — exact effect sizes are Plan-phase
   calibration, not fixed here; if preservation genuinely requires a
   new spoilage/decay concept that doesn't exist today, that
   requirement is named explicitly as a prerequisite (and surfaced to
   the user per the "ask first" Boundary above) rather than silently
   worked around or silently dropped.
7. Code review confirms no new `ActionKind`, no new `TerrainType`, and
   no `BiologicalState`/`Tile` field beyond the two that already
   existed before this spec.

## Open Questions

- **Exact ignition trigger** (what combination of held/adjacent
  materials, via `Manipulate`, counts as "enough to start a fire") —
  Plan-phase design decision, same treatment D1.4's qualifying-tool
  threshold got.
- **Thermal-buffer coefficients per terrain** — Plan-phase calibration
  placeholder, not guessed-and-locked; same discipline as every
  other uncalibrated constant across this project's recent work.
- **Does preservation need a new spoilage/decay mechanic?** Checked:
  neither `ecology::ResourcePool` nor `biology::BiologicalState.
  carried_resources` models decay over time today — a carried resource
  just sits at whatever quantity it is until spent. If preservation's
  honest meaning is "slows decay," decay must first exist to be
  slowed. Resolve at Plan-phase start: either scope preservation as
  "extends how long a carried/stored item remains usable before some
  other mechanic consumes it" once that other mechanic is identified,
  or treat preservation as a deferred follow-up alongside built
  shelter, rather than forcing a new decay mechanic into this spec
  under schedule pressure.
- **Built/constructed shelter** — explicitly deferred (see Objective);
  worth its own follow-up once this spec's "found" shelter and fire
  are real and proven.
- **Chronicle reporting** (new `Event` variants for `ShelterFound`/
  `FireLit`/`FoodCooked`) — a cheap, natural follow-up task once this
  spec's mechanics exist, not part of this spec's own Success Criteria.
