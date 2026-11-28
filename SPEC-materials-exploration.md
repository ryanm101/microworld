# Spec: Genesis — Materials, Objects, and Exploration

Depends on `SPEC-survival-learning.md` (biology, motor system, ecology).
Does not require `SPEC-cognitive-evolution.md` or
`SPEC-communication-social.md`, though discoveries here may interact with
both later. Status: **not started**.

## Objective

Give the world physical objects with material properties (mass, volume,
density, hardness, sharpness, buoyancy, thermal properties, durability)
and physical interaction mechanics (move, combine, separate, attach,
break, apply force, heat, transfer energy) that make useful discoveries
*possible* without a scripted technology tree and without ever granting
knowledge directly. Extend this to primitive maritime mechanics
(buoyancy, floating-object interactions, persisted abstract transit) so
isolated/uninhabited islands remain reachable only through physically
earned discovery, never a teleport-style "travel to region" command.

## Tech Stack

Same workspace, no physics-engine dependency — material rules are
simplified, deterministic, and explicitly simulation-authored (not a
generic rigid-body simulator).

## Commands

- `make build`, `make test`, `make lint`
- `make experiment-materials SEED=<n>` — measures discovery rate of
  configured useful object combinations across generations.

## Project Structure

```
crates/
  materials/
    properties/     mass, volume, density, hardness, sharpness, strength,
                   flexibility, friction, buoyancy, thermal, durability
    interactions/     combine, separate, attach, detach, apply_force,
                   heat_transfer
  exploration/
    buoyancy/          floating-object physics, displacement, passenger/
                   cargo capacity derived from material properties
    transit/            persisted abstract maritime transit representation
                   (individuals at sea still experience hunger/thirst/
                   fatigue/weather/injury/death)
```

## Code Style

Material laws live in the simulator, not as a lookup table the
individual can query:

```rust
pub struct MaterialProperties {
    pub mass: f32,
    pub volume: f32,
    pub density: f32,
    pub hardness: f32,
    pub sharpness: f32,
    pub buoyancy: f32,
    pub durability: f32,
}
```
No `is_useful_tool: bool` or similar semantic shortcut fields anywhere.

## Testing Strategy

- Unit tests: material combination/separation produces physically
  consistent resulting properties (mass/volume conservation where
  applicable); buoyancy calculation correctness against known density/
  displacement cases.
- Property-based tests: no object interaction grants knowledge/action
  capability directly — only changes physical properties that downstream
  sensing/motor code must independently exploit.
- Scientific tests: measure (not force) emergence of useful combinations
  (e.g., sharp stone reducing processing effort) across generations and
  seeds; report discovery rate and retention/loss across generations
  (knowledge can disappear if untransmitted) rather than asserting
  invention happened.

## Boundaries

- **Always:** define material interactions as physical law, not
  semantic shortcuts; let individuals' motor/sensory systems be the only
  way they can exploit a material property.
- **Ask first:** adding any new terrain/resource type that materials
  depend on; changing buoyancy/displacement formulas after they're
  calibrated.
- **Never:** implement BUILD_BOAT, INVENT, or similar high-level actions;
  auto-grant boat-building or tool knowledge; implement an unrestricted
  travel-to-region command; guarantee discovery occurs by a fixed date.

## Success Criteria

1. Objects have material properties and obey defined combination/
   separation/breakage rules.
2. At least one useful discovery pathway is physically possible (e.g.,
   sharp stone reduces processing effort) without being scripted to
   occur.
3. Buoyant material combinations can support weight per calculated
   displacement; floating objects behave consistently with their
   properties.
4. Individuals at sea continue to experience ordinary biological drives
   and can die; there is no free/instant travel between regions.
5. An uninhabited island (Region E in the source doc's example geography)
   can remain undiscovered indefinitely if no viable physical pathway is
   found or exploited.
6. Knowledge of a useful combination can be lost if the individuals who
   found it die without it propagating (consistent with no inherited
   acquired knowledge, per `SPEC-survival-learning.md`).

## Open Questions

- Exact set of "useful" combinations to calibrate for (the source doc
  gives illustrative examples, not a complete list) — resolve a small
  starting set in Plan phase, expand empirically.
- Whether persisted abstract maritime transit is sufficient for this
  spec or whether dedicated ocean regions (source doc §16) are needed —
  default to the abstract representation; dedicated ocean regions would
  be a scope increase requiring its own spec.
