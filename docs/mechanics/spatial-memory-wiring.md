# Spatial Memory → Decision Wiring

`memory::SpatialMemory` was built and fully tested in isolation during
Phase B, but was never read by any brain's decision logic in any tick
loop (confirmed by grep across every tick loop in this project before
this was fixed). This doc describes the real wiring now demonstrated,
and what remains a genuine follow-up.

## What's actually implemented

- `SpatialMemory::strongest() -> Option<(Location, f32)>` — new
  accessor returning the single most-salient remembered location (the
  "best place I know of to go"), same `max_by`-on-salience pattern as
  `EpisodicMemory::most_salient()`.
- `tests/integration/tests/spatial_memory_biases_movement.rs`
  demonstrates the real pathway: `encode_with_spatial_signal` writes
  direction_x/direction_y/salience toward `strongest()`'s location
  into `senses::Observation`'s otherwise-unused `internal[4..7]` slots
  — never a semantic `go_here: Location` shortcut, the same kind of
  relative-direction float signal every other sense in this project
  uses, and zero when the memory is empty.
- **Per this project's "no high-level commands" rule, this does not
  override the brain's decision.** It's a real, perceivable *input*,
  and the brain must *learn* to act on it like any other sense — proven
  by the test: a `brain-tabular` instance repeatedly rewarded for
  choosing `Move(East)` whenever the spatial-memory signal points East
  learns to do so reliably (with exploration disabled, deterministically);
  the *same trained brain*, given identical hunger but an empty
  spatial memory (all-zero signal), does **not** reproduce that
  East-seeking behavior — proving the bias is caused by the remembered
  location, not by hunger alone or by chance.

## How to tweak this

- `internal[4..6]` is direction (unit vector, consistent with
  `ForageSignal`'s direction encoding), `internal[6]` is the raw
  `salience` value from `SpatialMemory` (already `0.0..=1.0`-clamped by
  that crate).
- Which slots carry this signal is a convention of the *caller*
  (`encode_with_spatial_signal`), not something `senses`/`memory`
  enforce — a different tick loop could choose different slots, as
  long as it's consistent for its own population and doesn't collide
  with another signal already using those slots.

## Still a real, named follow-up

**No production tick loop** (`checkpoint_b3_brain_loop.rs`, B5.2's
`population.rs`, or any `experiment-runner` experiment) currently calls
`SpatialMemory::remember()` when an individual successfully forages, or
reads `strongest()` into its real `Observation`. This doc's test proves
the pathway *works* and *is learnable* — it does not claim any existing
population has actually learned to return to remembered food sources,
since no population has been given the chance to yet. Wiring one real
tick loop to record a remembered location on every successful
`ecology::ForagingGrid` consumption, and to encode it the same way this
test does, is the next concrete step — and should include running the
population for enough ticks to see whether any brain architecture
actually learns to exploit it, the same "run it and report honestly"
discipline as every other experiment in this project.
