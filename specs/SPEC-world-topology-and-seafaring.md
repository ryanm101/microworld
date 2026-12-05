# SPEC: World Topology, Swimming, and Seafaring

## Origin

The live 6-region deployment today is a flat, uniform 3x2 grid where
every region is land-adjacent to its neighbors
(`migration::RegionGridLayout::default()`'s column/row math). The
user's actual intended world (shared as a diagram) is irregular:
variable-size landmasses — a 3-region "Founding continent," a 2-region
"Second island," single-region islands, and so on — connected to each
other not by land but by "maritime routes," explicitly **not**
automatically available connections. The point, in the user's own
words: isolation by water is what gives a population a real reason to
*discover* travel by water — swimming short distances, building a boat
for longer ones. Nothing about this should be a scripted unlock; it
should be the same "earned, not asserted" standard every mechanic in
this project already holds to.

Each region/letter in the diagram maps to one physical ESP32 — this is
the real target topology for actual hardware deployment, not just a
dev-cluster convenience.

## What already exists that this spec reuses (verified directly)

- **`materials::MaterialProperties::buoyancy`** — a real field, already
  validated, already correctly volume-weighted by `materials::
  interactions::combine`/preserved by `separate` (confirmed: both have
  passing tests exercising buoyancy specifically). **Never read by
  anything** — no `qualifies_for_sailing`-style function exists
  anywhere, the same "declared but not implemented" gap this project
  has already found and closed twice this session
  (`materials::separate`, `carried_resources`).
- **`ecology::raw_materials::material_range_for`** — real, placed,
  terrain-sampled buoyancy ranges already exist per terrain. Forest is
  the clear standout (`0.2..0.6`, the highest ceiling of any terrain —
  wood floats), matching real-world intuition without this spec
  inventing anything new about where buoyant material comes from.
  Highland/Desert/ShallowWater all sample *negative* buoyancy (rock
  sinks) — already physically coherent.
- **`crates/migration`** — the real, tested, consensus-backed
  transaction FSM (`MigrationCoordinator`), already wired live into
  `region-node` (`SPEC-colonization-and-migration.md`). This spec adds
  a second, parallel *eligibility* path into the same transaction
  machinery — it does not touch the transaction FSM itself.
- **`energy_capacity`/`energy`** (`SPEC-energy-and-nutrition.md`) — the
  real, already-built nutritional-ceiling/current-energy model. This
  spec's swimming cost is a real `energy` expenditure through this
  existing system, not a new vitals field.
- **`qualifies_for_hunting`** (`crates/simulation-core/src/lib.rs`) —
  the exact pattern this spec's `qualifies_for_sailing` mirrors: a
  primary threshold (sharpness/buoyancy) plus a secondary, mostly non-
  discriminating floor (hardness/volume), calibrated against real
  `material_range_for` ranges so a single raw object is marginal and
  real crafting (`combine`) is what reliably qualifies.

## Decisions

1. **Topology becomes an explicit graph, not grid math.**
   `RegionGridLayout`'s column/row formula is replaced by an explicit,
   configurable topology: a list of regions grouped into landmasses,
   land edges within a landmass (unchanged legality —
   `attempt_boundary_crossing`'s terrain/edge checks still apply
   exactly as today), and water edges between landmasses, each carrying
   a real **distance**. This is what actually supports the diagram's
   irregular shape (3+2+1+3+1 regions across 5 landmasses) — grid math
   cannot express it.
2. **No boolean "can cross water" gate — a real energy cost instead.**
   A maritime crossing attempt costs real `energy`, proportional to the
   water edge's distance. Swimming (no held object required) pays the
   full cost. This is why short distances are "swimmable" and long ones
   aren't: not an arbitrary distance threshold, but because a real
   individual's `energy`/`energy_capacity` genuinely can't cover a long
   crossing's real cost — the same "earned through real mechanics"
   standard this project holds everywhere else. An individual who
   attempts a crossing they can't actually afford pays with real health
   (via the existing `energy_capacity`-collapse-is-starvation pathway,
   or a direct real consequence — Plan phase decides exactly which,
   see Open Questions) — a real, honest "drowning" outcome, not a
   silently blocked action.
3. **A real boat reduces the cost, it doesn't bypass the check.**
   `qualifies_for_sailing(props: &MaterialProperties) -> bool` (mirrors
   `qualifies_for_hunting` exactly): `buoyancy >= MINIMUM_SAILING_
   BUOYANCY` and `volume >= MINIMUM_SAILING_VOLUME` — a real held
   object, built the same way every other tool in this project is
   (`Manipulate`/`materials::interactions::combine`, the identical
   mechanism that already turns a marginal raw Forest object into a
   qualifying hunting tool). Holding a qualifying boat substantially
   reduces the real energy cost of a maritime crossing, making
   distances that would kill a swimmer actually survivable — this is
   the real, mechanical reason a population would ever bother building
   one, not a scripted requirement.
4. **Land crossings are completely unaffected.** This spec adds a
   parallel path for maritime routes; it does not change
   `attempt_boundary_crossing`, `RegionGridLayout`'s land-adjacency
   role, or anything about the already-built land migration mechanism.

## Project Structure

```
crates/
  migration/
    topology.rs   new — WorldTopology (landmasses, land edges, water
                  edges with real distances), replacing
                  RegionGridLayout::default()'s grid-math with explicit,
                  configurable data. A literal encoding of the user's
                  diagram becomes this spec's own reference/test
                  topology, the same way RegionGridLayout::default()'s
                  doc comment currently names "the fixed 6-region,
                  3-wide-by-2-tall world."
crates/
  simulation-core/
    (qualifies_for_sailing, swimming/boat-assisted energy-cost
     functions — same module as qualifies_for_hunting)
applications/
  region-node/
    (wiring only: a real crossing attempt against a water edge checks
     distance-driven energy cost instead of attempt_boundary_crossing's
     simple terrain legality, then proceeds through the existing,
     unmodified MigrationCoordinator exactly like a land crossing does)
```

## Success Criteria

1. A real `WorldTopology` encoding the user's diagram (5 landmasses,
   10 regions, the exact land/water edges shown) round-trips through
   real adjacency queries correctly — proven by direct inspection
   against the diagram, not just internal consistency.
2. A real individual at a real coastal edge, attempting a short water
   crossing with no held object, succeeds and survives — proven
   against real `energy`/`energy_capacity` state through a real tick.
3. The same individual attempting a real *long* water crossing with no
   held object measurably fails to survive it (a real, attributable
   consequence, not a silent block) — proven the same way.
4. A real individual holding a real object that passes
   `qualifies_for_sailing` attempts the same long crossing that killed
   the swimmer in Criterion 3, and survives — proven end-to-end, not
   asserted from the cost formula alone.
5. A real raw Forest-sourced object alone only marginally/inconsistently
   qualifies for sailing; a real `Manipulate`/`combine`d object
   reliably does — mirrors `qualifies_for_hunting`'s own calibration
   discipline, checked directly against `material_range_for`'s
   buoyancy ranges, not assumed.
6. Land crossings (`SPEC-colonization-and-migration.md`'s existing
   mechanism) are provably unaffected — the full existing migration
   test suite still passes unchanged.

## Boundaries

- **Not in scope**: fully procedural landmass/continent generation
  (plate-tectonics-style world-building) — this spec's topology is
  explicit/configurable data, matching the diagram as a concrete
  reference configuration, not an algorithm that invents new shapes.
  A plausible future extension, explicitly deferred.
- **Not in scope**: naval combat, cargo capacity, multi-passenger boats
  (one individual per crossing attempt, matching how land migration
  already works one individual at a time).
- **Never**: let a maritime crossing bypass the real
  `MigrationCoordinator` transaction FSM (reuse it exactly as land
  crossings do); let `qualifies_for_sailing` invent a new material
  property (reuse `buoyancy`, already real); let this spec change
  `attempt_boundary_crossing`'s existing land-legality rules.

## Open Questions (for Plan phase)

- Exact real consequence for a failed long swim — full death via
  `energy_capacity` collapse (simplest, reuses the existing starvation
  pathway exactly), or a distinct real injury/exhaustion consequence.
  Either is honest; Plan phase picks and documents which.
- Exact cost-per-distance-unit and `MINIMUM_SAILING_BUOYANCY`/`VOLUME`
  thresholds — placeholders, calibrated the same "measured against the
  canary survival test" way every other constant in this project has
  been.
- Whether `WorldTopology` is loaded from a config file/CLI flag or
  compiled in as a named reference topology (mirroring
  `RegionGridLayout::default()`'s current compiled-in convenience) —
  implementer's call for the Plan phase, either is consistent with this
  project's existing conventions.
