# Ecology (`crates/ecology`)

Finite and renewable resource pools: consumption, logistic regeneration,
depletion. Describes the code as it exists today.

## What's actually implemented

- A `ResourcePool` tracks one resource (`ResourceKind`) at one location:
  current `quantity`, a `capacity` ceiling, and a `regeneration_rate`.
- `ResourceKind::is_renewable()` is a hardcoded, binary classification:
  `Stone` and `Flint` are finite (never regenerate); every other kind
  (`FreshWater`, `Fruit`, `Roots`, `Seeds`, `Vegetation`, `Wood`, `Fish`,
  `AnimalBiomass`) is renewable.
- `consume(amount)` removes up to `amount`, capped at whatever stock
  remains — it returns the amount actually removed, and quantity never
  goes negative, by construction (it's `amount.min(self.quantity)`, not
  a check-then-subtract that could race or overshoot).
- `regenerate()` advances one tick of **logistic growth**:
  `quantity += rate * quantity * (1 - quantity / capacity)`, clamped to
  `[0, capacity]`. This is a no-op for finite resources, and also a
  no-op once quantity has been driven to exactly zero — logistic growth
  has no stock to grow *from* at zero, so a renewable resource depleted
  to exactly zero stays at zero forever. This is deliberate: it's what
  "sustained overconsumption can drive a renewable resource to
  permanent local depletion" (SPEC-survival-learning.md §17.2) means
  mechanically, not a bug.

## Configuration

**Already fully configurable, per-pool, via the constructor** — nothing
was retrofitted here because nothing needed to be:

```rust
ResourcePool::new(kind: ResourceKind, quantity: f32, capacity: f32, regeneration_rate: f32)
```

- To make a resource regenerate faster, pass a higher
  `regeneration_rate` when constructing that pool (there is no global
  default rate to tune — every pool gets its own rate at construction
  time, which is the point: a poor region's `Vegetation` pool and a
  rich region's `Vegetation` pool can simply be constructed with
  different rates/capacities).
- To make resources more abundant/scarce, change `capacity` at
  construction.
- There is currently no world-level "resource distribution" config that
  decides what pools exist where and with what starting values — that
  wiring (geography → which resources exist in which region, at what
  starting quantities) doesn't exist yet; it's downstream of this crate,
  not inside it.

## Terrain-aware foraging (`ForagingGrid`) — fixes the "shared pool" gap

Previously, every tick loop in this project gave a whole region one
shared `ResourcePool` that `Ingest` could draw from regardless of
position — not real foraging, since there was nothing spatial to find.
`ForagingGrid::generate(region, config, seed)` fixes this: it scatters
real per-tile `ResourcePool`s across a `geography::RegionMap`, with
**which resource kind appears determined by that tile's terrain**
(`foraging_kinds_for`) — e.g. `Coast`/`ShallowWater` yield `Fish`,
`Forest` yields `Fruit`/`Vegetation`/`AnimalBiomass`, `Mountain`/
`DeepOcean` (already impassable) yield nothing. This is what makes
geographically isolated regions (different terrain mixes, per
`geography`'s own seeded generation) capable of having genuinely
different foraging profiles, per SPEC-survival-learning.md §14.2/§16 —
validating that isolation actually produces diverging populations is
separate, not-yet-attempted experimental work.

`ForagingGrid::consume_at(x, y, amount)` only yields anything if there's
a real patch at that exact tile — an individual must navigate there
first; `nearest_within(from_x, from_y, max_range)` is the perceivable
signal (direction/distance/abundance, never a semantic lookup) a sensory
encoding can use to let a brain learn to forage at all. See
`docs/mechanics/senses.md` and `docs/mechanics/biology.md` for how
`applications/experiment-runner`'s cognitive-evolution experiment wires
this into observation and the real energy-restoration mechanic.

**How to tweak this:** `ForagingConfig::placement_probability` (default
**0.35**, not the original 0.08) controls patch density — raise it for
abundant, easy-to-find food; lower it to make foraging a harder
problem. `patch_capacity` behaves like any other `ResourcePool`'s
capacity; regeneration rate is now split in two —
`gathering_regeneration_rate` (plants, water) vs.
`hunting_regeneration_rate` (animal biomass, fish, via
`ResourceKind::is_hunted`) — rather than one flat rate for every kind.
`foraging_kinds_for`'s match arms are the terrain→resource-kind mapping
itself — edit directly to change which terrain yields what.

**0.35 is a measured value, not a guess.** The original 0.08 was found
to produce guaranteed total population extinction on the live deployed
cluster — confirmed via a 10-seed, 2,500-tick sweep of a real
20-founder population (`applications/region-node`'s
`a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all`
test exercises the 0.35 point specifically; the full comparative sweep
is below for anyone retuning this):

| `placement_probability` | Overall survival (ticks 1-2,500) |
|---|---|
| 0.08 (original default) | ~12% |
| 0.25 | ~73% |
| 0.30 | ~73% |
| 0.35 (current default) | ~76% |
| 0.40 | ~82% |
| 0.50 | ~85% |

Diminishing returns set in well before 0.50, so 0.35 was chosen to fix
the actual sustainability problem while keeping real scarcity (not
"food everywhere"). Reproduce this by constructing a `RegionPopulation`
(or the lower-level `RegionRuntime`/`generate_population`/
`advance_individual_one_tick` pieces directly) with a custom
`ForagingConfig::placement_probability`, running ~2,500 ticks, and
counting living individuals across several seeds — see
`applications/region-node/src/main.rs`'s test module for the exact
pattern.

## Interface-driven design: audited, no new trait introduced

The logistic-growth formula inside `regenerate()` is the one place in
this crate that could plausibly become a swappable `RegenerationStrategy`
trait (linear growth, seasonal growth, etc., as alternatives). Audited
and declined for now: SPEC-survival-learning.md's own comparative
experiments (§35.1) contrast *abundant vs. scarce* resources — a
parameter difference (`rate`/`capacity`, already configurable above),
not an algorithm difference. No planned experiment needs two
regeneration algorithms coexisting in the same running world. If that
changes, this is the right place to introduce the trait.
