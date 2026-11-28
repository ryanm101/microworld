# Materials (`crates/materials`)

Material properties and the two core physical interactions implemented
so far: `combine` and `separate`. Describes the code as it exists today
— this is a first slice; `apply_force`/`heat_transfer`/`attach`/`detach`
and the `exploration` crate's buoyancy/transit mechanics are follow-up
work tracked in `tasks/todo-materials-exploration.md` (M2/M3), not built
yet.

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
themselves, not a harvesting/object-spawning pipeline. That's explicitly
scoped to M2 in `tasks/todo-materials-exploration.md`.

## Interface-driven design: audited, no new trait introduced

Considered a `CombinationStrategy` trait (to allow different combine
formulas to coexist). Declined for the same reason `motor`'s legality
rules and `ecology`'s regeneration formula declined one: there is
exactly one set of material laws in force for the whole world at a
time, not multiple implementations that need to coexist simultaneously
(the `Brain`/`Transport`/`Storage` case). Revisit only if a genuine
need for two different physical-law implementations to coexist in one
running world ever arises.
