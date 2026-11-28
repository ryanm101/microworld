# Geography (`crates/geography`)

Tile-based world substrate: global coordinates and seeded procedural
terrain generation. This describes the code as it exists today, not the
long-term vision in `SPEC-survival-learning.md`.

## What's actually implemented

- The world is a grid of regions, each `REGION_SIZE × REGION_SIZE` tiles
  (`REGION_SIZE = 64`, a compile-time constant — see "Not configurable"
  below).
- Regions lay out on a shared grid, `LAYOUT_COLUMNS = 3` wide (so region
  0 is at global `(0,0)`, region 1 at `(64,0)`, region 2 at `(128,0)`,
  region 3 at `(0,64)`, and so on). `region_origin(RegionId)` computes
  this.
- Every tile's three physical fields — `elevation`, `temperature`,
  `moisture` — are sampled from **one continuous value-noise field per
  field type**, keyed by `(seed, channel, global_x, global_y)`. Because
  every region samples the *same* global field rather than running its
  own independent generator, two adjacent regions' shared boundary is
  automatically continuous — there is no seam-stitching step, and none
  is needed.
- The noise itself (`src/noise.rs`) is a hand-rolled hash-based value
  noise: lattice points are hashed with a SplitMix-style mixing
  function, then bilinearly interpolated with a smoothstep curve. It is
  not Perlin/Simplex noise, and it isn't trying to be — it only needs to
  be deterministic and continuous, which it is.
- `terrain::classify_with` turns the three fields into a `TerrainType`
  via a fixed if/else cascade of threshold comparisons (see
  `TerrainThresholds` below). `TerrainType::is_passable()` is a simple,
  hardcoded rule: everything is passable except `DeepOcean` and
  `Mountain`. (Whether that rule is actually *enforced* that way, or can
  be overridden, is the `motor` crate's concern — see
  `docs/mechanics/motor.md`.)

## Configuration

### `NoiseConfig` — terrain roughness

```rust
pub struct NoiseConfig {
    pub elevation_cell_size: i64,   // default 16
    pub temperature_cell_size: i64, // default 32
    pub moisture_cell_size: i64,    // default 20
}
```

`cell_size` is the spacing, in tiles, between the noise lattice points
for that field. **Smaller = rougher terrain** (more, smaller features,
sharper elevation changes between adjacent tiles); **larger = smoother
terrain** (fewer, bigger features). To make terrain rougher, lower
`elevation_cell_size`; to make climate zones (temperature/moisture) vary
over shorter distances, lower their cell sizes.

Use it via `generate_region_with(seed, region, &NoiseConfig { .. }, &TerrainThresholds::default())`.
`generate_region(seed, region)` is a convenience wrapper that always
uses `NoiseConfig::default()`.

### `TerrainThresholds` — how much of the world is ocean/mountain/desert/etc.

```rust
pub struct TerrainThresholds {
    pub deep_ocean_max_elevation: f32,    // default 0.28
    pub shallow_water_max_elevation: f32, // default 0.34
    pub coast_max_elevation: f32,         // default 0.38
    pub highland_min_elevation: f32,      // default 0.68
    pub mountain_min_elevation: f32,      // default 0.85
    pub ice_max_temperature: f32,         // default 0.15
    pub wetland_min_moisture: f32,        // default 0.7
    pub forest_min_moisture: f32,         // default 0.5
    pub desert_min_temperature: f32,      // default 0.75
    pub desert_max_moisture: f32,         // default 0.3
}
```

Classification order (first match wins): deep ocean → shallow water →
coast → mountain → highland → ice → wetland → forest → desert →
grassland (fallback). To make the world more oceanic, raise
`deep_ocean_max_elevation`. To get more deserts, raise
`desert_min_temperature` down or `desert_max_moisture` up (loosen
either threshold). Use it via `classify_with(elevation, temperature,
moisture, &TerrainThresholds { .. })`, or `generate_region_with(...)`
to apply it across a whole region.

### Not configurable (hardcoded, on purpose, for now)

- **`REGION_SIZE` (64)** and **`LAYOUT_COLUMNS` (3)** — these are
  structural: `REGION_SIZE` is baked into `RegionMap`'s internal tile
  array layout and into `motor`'s bounds checking (`motor::evaluate_action`
  imports `geography::REGION_SIZE` directly as a compile-time constant).
  Making this a runtime parameter would require threading it through
  every crate that currently treats it as a known constant. Not done —
  flagged as a real limitation, not an oversight, if region size ever
  needs to vary per-world.
- **`TerrainType::is_passable()`'s hardcoded rule** — this is the
  structural default; the actual *enforced* legality rule is
  configurable, but one level up, in `motor::MotorConfig` (see
  `docs/mechanics/motor.md`).

## Interface-driven design: audited, no new trait introduced

Terrain generation could in principle be made pluggable (a
`TerrainGenerator` trait with the current value-noise implementation as
one of several). It wasn't, deliberately: terrain generation is a
world-wide law of nature (per the project's core principle — "we define
the laws of nature, inhabitants determine what emerges"), not something
that needs to vary *per-instance within a single running world* the way
`Transport`/`Storage`/`Brain` do (different platforms, different
individuals, coexisting simultaneously). There's exactly one algorithm
in use, no second implementation is needed for any currently-planned
experiment, and the tunable knobs above already cover the
experiment-worthy dimensions (roughness, classification thresholds).
Introducing a trait with a single implementation would be premature
abstraction. If a genuinely different generation algorithm (e.g.
plate-tectonics-based) is ever needed *alongside* this one in the same
world, revisit this.
