# Materials (`crates/materials`)

Material properties, two core physical interactions (`combine`/
`separate`), and the discovery-pathway effort mechanic. Describes the
code as it exists today — `apply_force`/`heat_transfer`/`attach`/
`detach` are still unbuilt follow-up work (see
`tasks/todo-materials-exploration.md`); maritime exploration now lives
in the sibling `crates/exploration` (its own doc,
`docs/mechanics/exploration.md`).

## What's actually implemented

- `MaterialProperties`: `mass`, `volume`, `density`, `hardness`,
  `sharpness`, `buoyancy`, `durability` — the exact field set from
  `SPEC-materials-exploration.md`'s Code Style block. The broader source
  material (§29.1) lists more fields (`strength`/`flexibility`/
  `friction`/`thermal_properties`) — deliberately not modeled yet; add
  them only when a mechanic actually needs one, not speculatively.
- `density` is **derived**, not an independent input: `MaterialProperties::new`
  computes it from `mass/volume` and rejects non-finite or out-of-range
  inputs (negative mass/hardness/sharpness/durability, non-positive
  volume, non-finite buoyancy — buoyancy itself may be negative;
  dense materials sink).
- `combine(a, b)`: mass/volume are additive (conserved); density is
  re-derived from the new mass/volume; hardness/sharpness take the
  `max` of the two inputs (an attached sharp edge stays sharp); durability
  takes the `min` (weakest-link — a composite breaks as easily as its
  most fragile part); buoyancy is **volume-weighted**, not a plain
  average, because it's an intensive property like density, not an
  extensive one like mass.
- `separate(object, fraction)`: splits one object into two parts by
  `fraction` (must be strictly inside `(0, 1)` — `0`, `1`, negative, and
  `NaN` are all rejected). Mass/volume split proportionally; density/
  hardness/sharpness/buoyancy/durability are **preserved** on both parts
  — breaking a rock in half yields two pieces of the same rock.

**`combine` and `separate` are not inverses of each other.** Once two
objects are combined, their individual identities are gone (hardness/
sharpness/durability were reduced to `max`/`max`/`min`, buoyancy was
weight-averaged) — separating the result back apart recovers two
proportional pieces of *that composite*, not the original two inputs.
This is deliberate, not a bug: `combine` models permanent attachment/
fusion, `separate` models breaking a single (already-fused-or-not)
object.

## Discovery pathway: sharpness reduces processing effort (M2, Success Criterion 2)

`processing::effort_multiplier(sharpness, config)` is the physical law
behind "a sharp stone reduces processing effort" — at `sharpness == 0.0`
(no tool) it's exactly `1.0` (no discount); as sharpness rises, it falls
monotonically toward `config.floor_multiplier` (effort can shrink, but
never to zero — there's always some irreducible cost).
`apply_effort_multiplier(base_effort, sharpness, config)` scales a base
cost by that multiplier.

The real biological consequence lives in `crates/biology::processing::apply_processing_cost`:
it deducts energy from a `BiologicalState`, scaled by an optional tool's
sharpness. Proven directly: performing the same action with a sharp
stone leaves measurably more energy remaining than with no tool, and
more than with a duller tool (`crates/biology/src/processing.rs`'s
tests compare `BiologicalState::energy()` after, not just the
multiplier in isolation).

**What this does not do:** give a brain any way to choose, hold, or
discover a tool — there's no inventory/held-item concept in this
project yet. This is the physical law an inventory-aware tick loop
would call into, not that loop itself. Wiring a brain's `Grasp`/`Ingest`
sequence to actually pick an object and pass its `sharpness` through is
future integration work, not part of this slice.

### How to tweak this

| Knob | Location | Effect |
|---|---|---|
| `floor_multiplier` | `materials::ProcessingEffortConfig` | Lower = tools can save more effort at the extreme; must stay in `(0.0, 1.0]` |
| `sharpness_scale` | `materials::ProcessingEffortConfig` | Higher = a given sharpness reaches its effort savings sooner |

## Configuration

There is currently **no configuration** for the `combine`/`separate`
formulas themselves — max/min/weighted-average/conservation are treated
as physical law for this world, the same way `motor`'s legality rules
and `ecology`'s logistic regeneration formula are law, not a per-
experiment knob (see those crates' docs for the same reasoning).

What *is* a natural future config point, not yet built: per-material
starting property values (e.g. "what are Stone's mass/hardness/
sharpness when harvested from the ground") — that wiring doesn't exist
yet, since this slice only implements the interaction functions
themselves, not a harvesting/object-spawning pipeline.

## Interface-driven design: audited, no new trait introduced

Considered a `CombinationStrategy` trait (to allow different combine
formulas to coexist). Declined for the same reason `motor`'s legality
rules and `ecology`'s regeneration formula declined one: there is
exactly one set of material laws in force for the whole world at a
time, not multiple implementations that need to coexist simultaneously
(the `Brain`/`Transport`/`Storage` case). Revisit only if a genuine
need for two different physical-law implementations to coexist in one
running world ever arises.
