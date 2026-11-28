# Implementation Plan: Materials, Objects, and Exploration

Covers `SPEC-materials-exploration.md`. Depends on `SPEC-survival-learning.md`
(done: biology, motor, ecology, geography all exist). Independent of
`SPEC-cognitive-evolution.md`/`SPEC-communication-social.md` — being
implemented in parallel with those by separate tracks; this plan does
not touch their crates.

## Overview

Give the world physical objects with material properties and physical
interaction mechanics (combine/separate/attach/break/apply-force/heat),
simplified and deterministic (no physics engine), such that useful
discoveries are *possible* without being scripted — and extend this to
primitive maritime mechanics so isolated islands require a physically
earned pathway to reach, never an instant travel command.

## Architecture Decisions

- `MaterialProperties` as a plain data struct per the spec's own Code
  Style block (mass/volume/density/hardness/sharpness/buoyancy/
  durability) — no `strength`/`flexibility`/`friction`/`thermal`
  fields yet; the spec's §29.1 source material lists more, but the
  spec's own canonical struct (the one actually given as Code Style)
  is the smaller set. Extend later if a mechanic genuinely needs one of
  the omitted fields, rather than speculatively modeling unused data.
- No material "catalog"/recipe table (e.g. `MaterialKind::Stone` with
  hardcoded properties) — objects carry their own properties, and
  `combine`/`separate` derive resulting properties from input
  properties via fixed physical-law functions. This keeps the door open
  for genuinely emergent combinations rather than a disguised tech tree.
- `combine`/`separate` are NOT perfect inverses of each other —
  `combine` can model attaching dissimilar materials (composite
  properties), while `separate` models breaking a single object into
  proportional parts (same intensive properties, split extensive ones).
  Documented explicitly in `docs/mechanics/materials.md` so this isn't
  mistaken for a bug later.

## Task List

### M1 — Material Properties & Core Interactions (first slice, this pass)
- [ ] M1.1 `MaterialProperties` struct + validation (bounds, no NaN/negative)
- [ ] M1.2 `combine()` — mass/volume conservation, density re-derivation,
      max-hardness/sharpness, durability-as-weakest-link, volume-weighted
      buoyancy
- [ ] M1.3 `separate()` — proportional split, intensive properties
      preserved, invalid-fraction rejection

**Checkpoint M1:** Objects have material properties; combine/separate
obey the defined conservation/composition rules; invalid inputs are
rejected, not silently accepted.

### M2 — Discovery Pathway (follow-up)
- [ ] M2.1 Wire a real consequence of `sharpness` (or another property)
      into an existing action's cost/outcome (e.g. a sharp-enough grasped
      object reduces the energy cost of `Ingest`/processing) — this is
      Success Criterion 2 ("at least one useful discovery pathway is
      physically possible... without being scripted"). Needs a small,
      explicitly-scoped touch to `motor` or `biology` — coordinate with
      whichever crate owns energy-cost calculation before touching it.
- [ ] M2.2 `apply_force`/`heat_transfer`/`attach`/`detach` interactions
      beyond combine/separate, if still useful once M2.1 exists.

### M3 — Maritime Exploration (follow-up)
- [ ] M3.1 `exploration::buoyancy` — displacement calculation, passenger/
      cargo capacity derived from combined material properties
- [ ] M3.2 `exploration::transit` — persisted abstract maritime transit;
      individuals at sea keep experiencing hunger/thirst/fatigue/
      weather/injury/death; no instant travel-to-region command

**Checkpoint M3 (= spec done):** All of `SPEC-materials-exploration.md`'s
Success Criteria 1-6 pass, including the uninhabited-island-stays-
undiscovered and knowledge-can-be-lost criteria (the latter falls out of
`SPEC-survival-learning.md`'s existing no-acquired-inheritance rule —
verify, don't reimplement).

## Open Questions

- Exact "useful combination" to target for M2.1 — sharp-stone-reduces-
  processing-effort is the spec's own example; use it unless a better
  candidate emerges once wired.
- Whether M3 needs dedicated ocean regions or the abstract transit
  representation suffices — spec defaults to abstract; revisit only if
  M3 proves it insufficient.
