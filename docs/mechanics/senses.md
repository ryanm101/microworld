# Senses (`crates/senses`)

Bounded, non-semantic sensory observation encoding. Describes the code
as it exists today.

## What's actually implemented

`Observation` is exactly five fixed-length `f32` arrays, nothing else:

| Channel     | Length | Constant        |
|-------------|--------|------------------|
| `internal`  | 8      | `INTERNAL_LEN`   |
| `visual`    | 28     | `VISUAL_LEN`     |
| `auditory`  | 16     | `AUDITORY_LEN`   |
| `tactile`   | 8      | `TACTILE_LEN`    |
| `smell`     | 4      | `SMELL_LEN`      |

Total: 64 (`TOTAL_LEN`), matching SPEC-survival-learning.md's proposed
budget — `VISUAL_LEN` was reduced from 32 to 28 when `smell` was added,
to keep the total at 64 rather than growing the budget. Every value is
clamped to `-1.0..=1.0` on construction (`Observation::new`) — negative
values are meaningful (e.g. relative bearing), so this is not a
`0.0..=1.0` range like most of `biology`'s fields.

`Observation` carries an `encoding_version: u16` field
(`ENCODING_VERSION`, currently `2` — bumped from `1` when `smell` was
added, since the channel layout changed), checked via
`is_compatible_encoding()`. There is no field anywhere capable of
holding a semantic shortcut (`food_nearby: bool`, `enemy_detected: bool`,
etc.) — every field is `f32` or `[f32; N]`, by construction.

`all_values()` returns every one of the 64 floats, in channel order
(internal, visual, auditory, tactile, smell), as a flat iterator —
useful for a brain implementation that just wants one input slice, and
used by this crate's own tests to assert the "exactly 64 values"
structural guarantee.

`smell` is near-range chemical-signature detection, distinct from
`visual` mainly in that its real callers (see below) only populate it
when a sensed source is closer than a shorter threshold than vision
uses — it is not occlusion-aware (this project's geography has no
line-of-sight-blocking model yet to make "can smell through a hill but
not see it" a meaningful distinction), just shorter-range.

`internal[4..7]` carries a `memory::SpatialMemory`-derived signal where
wired (currently only
`tests/integration/tests/spatial_memory_biases_movement.rs`, not any
production tick loop — see that file and
`docs/mechanics/memory.md`/`docs/mechanics/spatial-memory-wiring.md`
for the demonstrated pattern and what's still a real follow-up):
direction_x/direction_y/salience toward the single most-salient
remembered location, all zero if the memory is empty. `internal[0..4]`
(health/hunger/thirst/energy) is the only range of `internal` populated
by any real tick loop today — slots 4-7 remain unused there.

## Configuration

**Nothing in this crate was made configurable**, and that's a deliberate
judgment call, not an oversight:

- `INTERNAL_LEN`/`VISUAL_LEN`/`AUDITORY_LEN`/`TACTILE_LEN` are
  compile-time array-length constants, not runtime config fields. They
  define `Observation`'s actual memory layout (`[f32; 8]`, not
  `Vec<f32>`), which is what gives the "exactly 64 floats, nothing else"
  structural guarantee real teeth. Converting these to runtime
  parameters would mean switching every array to a `Vec<f32>` with a
  runtime-checked length, which trades a compile-time guarantee for a
  runtime one — a real design tradeoff, not a trivial config
  extraction, and not done here.
- The `-1.0..=1.0` clamp range is a fixed normalization convention
  (consistent across every sensory channel), not a simulation parameter
  — there's no scenario where "let observations range from -2 to 2"
  would mean anything to whatever consumes them.
- `ENCODING_VERSION` is not meant to be "configurable" in the tunable-
  parameter sense; it's a version number you bump when the encoding's
  *meaning* changes, which is a code change, not a config change.

If per-architecture sensory budgets ever become a real requirement
(e.g. a cheaper brain wanting fewer visual inputs), that's a genuine
future redesign of this crate, not a config field to bolt on.

## Interface-driven design: audited, no new trait introduced

There's no alternate encoding scheme being swapped at runtime, and
`ENCODING_VERSION` already covers "this data was produced under a
different scheme" detection. No trait candidate here.

## Example consumer: encoding a foraging signal into `visual`

This crate itself stays a pure data container — populating `visual[]`/
`smell[]` is always the calling tick loop's job (see
`crates/communication`'s signal propagation for the same pattern).
Every tick loop in this project (`checkpoint_b3_brain_loop.rs`, B5.2's
`population.rs`, and every `experiment-runner` experiment) calls
`ecology::ForagingGrid::nearest_within(x, y, range)` once and, if it
returns a signal, writes `direction_x`/`direction_y`/
`distance_fraction`/`abundance_fraction` into `visual[0..4]` — never a
semantic `food_nearby: bool`, just the same kind of relative-direction/
distance values every other sense in this project uses. The *same*
signal, if its `distance_fraction` is within a shorter
`SMELL_RANGE_FRACTION` (currently `0.25`, defined per-caller — not a
constant in this crate) of the sensing range, also populates
`smell[0..3]` (direction_x/direction_y/abundance) — one grid query
serves both channels, rather than querying twice at two ranges. See
`docs/mechanics/ecology.md`'s "Terrain-aware foraging" section.
