# Senses (`crates/senses`)

Bounded, non-semantic sensory observation encoding. Describes the code
as it exists today.

## What's actually implemented

`Observation` is exactly four fixed-length `f32` arrays, nothing else:

| Channel     | Length | Constant        |
|-------------|--------|------------------|
| `internal`  | 8      | `INTERNAL_LEN`   |
| `visual`    | 32     | `VISUAL_LEN`     |
| `auditory`  | 16     | `AUDITORY_LEN`   |
| `tactile`   | 8      | `TACTILE_LEN`    |

Total: 64 (`TOTAL_LEN`), matching SPEC-survival-learning.md's proposed
budget. Every value is clamped to `-1.0..=1.0` on construction
(`Observation::new`) — negative values are meaningful (e.g. relative
bearing), so this is not a `0.0..=1.0` range like most of `biology`'s
fields.

`Observation` carries an `encoding_version: u16` field
(`ENCODING_VERSION`, currently `1`), checked via
`is_compatible_encoding()`. There is no field anywhere capable of
holding a semantic shortcut (`food_nearby: bool`, `enemy_detected: bool`,
etc.) — every field is `f32` or `[f32; N]`, by construction.

`all_values()` returns every one of the 64 floats, in channel order, as
a flat iterator — useful for a brain implementation that just wants one
input slice, and used by this crate's own tests to assert the "exactly
64 values" structural guarantee.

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

This crate itself stays a pure data container — populating `visual[]`
is always the calling tick loop's job (see `crates/communication`'s
signal propagation for the same pattern). `applications/experiment-
runner`'s cognitive-evolution experiment is the current reference
example for real hunter-gatherer foraging: it calls
`ecology::ForagingGrid::nearest_within(x, y, range)` and, if it returns
a signal, writes `direction_x`/`direction_y`/`distance_fraction`/
`abundance_fraction` into `visual[0..4]` — never a semantic
`food_nearby: bool`, just the same kind of relative-direction/distance
values every other sense in this project uses. See
`docs/mechanics/ecology.md`'s "Terrain-aware foraging" section.
