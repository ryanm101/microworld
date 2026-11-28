# Exploration (`crates/exploration`)

Buoyancy/load capacity and abstract maritime transit (M3, Success
Criteria 3-4). Describes the code as it exists today.

## What's actually implemented

- **Buoyancy**: `buoyancy::can_float(properties)` is `properties.buoyancy
  > 0.0`. `buoyancy::max_supported_load(properties, config)` derives an
  absolute load capacity from `volume * buoyancy * displacement_constant`
  (the buoyant force) minus the object's own `mass` — clamped at `0.0`,
  never negative, so an object that can't support even its own weight
  (or can't float at all) simply has zero capacity, not a number
  implying it drags other things down.
- There is no separate "vessel" type — a floating structure is just
  whatever `materials::combine()` (see `docs/mechanics/materials.md`)
  produces; buoyancy is volume-weighted on combination, same as every
  other intensive property.
- **Maritime transit**: `transit::MaritimeTransit::embark(destination,
  total_distance, vessel, traveler_mass, buoyancy_config)` is the one
  and only gate — it checks `max_supported_load(vessel) >=
  traveler_mass` and rejects the attempt outright (`EmbarkError::InsufficientBuoyancy`)
  if not. There is no separate "do I know this is possible" check,
  because no such knowledge representation exists; the physical
  capability check *is* the gate.
- Once embarked, `advance(speed)` reduces remaining distance by `speed`
  per call and reports whether that call completed the crossing.
  Repeated calls after arrival are no-ops (`false`, state unchanged) —
  arrival never overshoots or re-triggers. **There is no instant-arrival
  path**: reaching the destination always requires enough `advance`
  calls to cover `total_distance`, satisfying the spec's explicit "no
  unrestricted travel-to-region command" boundary structurally, not by
  convention.
- `MaritimeTransit` is `Serialize`/`Deserialize` — a world checkpointed
  mid-crossing resumes mid-crossing.

**What this does not do (by design):** apply hunger/thirst/fatigue/
weather/injury/death to the traveler during the crossing. That's
`crates/biology`'s job — the caller's tick loop must keep calling
`biology::apply_metabolic_consequences` (and whatever else the normal
tick loop does) for every tick a traveler spends in transit, same as
on land. This module only tracks progress toward the destination; it
deliberately does not duplicate biological state to avoid two sources
of truth for whether a traveler is still alive.

**What this does not do (out of scope entirely):** grant any vessel,
or the knowledge of how to build one. `embark` takes an already-built
`MaterialProperties` as a parameter — where that came from (discovery,
combination, pure luck) is the caller's problem, matching the spec's
explicit "do not automatically grant boat-building knowledge" boundary.

## Configuration

| Knob | Location | Effect |
|---|---|---|
| `displacement_constant` | `exploration::BuoyancyConfig` | Scales how much load capacity a unit of `volume * buoyancy` provides; tune if `buoyancy` values are calibrated on a different scale than "supportable mass per unit volume" |
| `total_distance` | per-call argument to `MaritimeTransit::embark` | How far a given crossing is — not a global constant, since different region-pairs are presumably different distances apart |
| `speed` | per-call argument to `advance` | How fast a given crossing proceeds per tick/call — caller's choice, not fixed here |

## Interface-driven design: audited, no new trait introduced

Buoyancy's formula and the transit gate are world-wide physical law,
not a per-experiment swappable algorithm — same reasoning as
`materials`' own audit (one law in force at a time, not multiple
coexisting implementations). Revisit only if a genuine need for two
different buoyancy/transit models to coexist in one running world
arises.
