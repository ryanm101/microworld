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

## Now wired into production (B5.3)

`applications/experiment-runner`'s B5.3 survival-learning comparison
(`run_and_measure`, the project's headline comparison) now calls this
for real, every tick, for every individual:

- `spatial_memory_signal(position, &individual.spatial_memory)` (a pure,
  unit-tested function with the same hand-computed-direction and
  zero-distance-is-not-NaN test coverage as `communication`'s signal
  math) computes the direction+salience toward `strongest()`'s location
  and feeds it into `sense()`'s `internal[4..6]` slots.
- `apply_tick_biology` now returns the amount of food actually consumed
  (previously discarded); when it's positive, `run_and_measure` calls
  `individual.spatial_memory.remember(position, consumed, tick)`.
- A dedicated end-to-end test
  (`successful_foraging_is_remembered_and_biases_the_signal_once_the_individual_moves_away`)
  proves the full chain — forage successfully → it's remembered → move
  away → the signal measurably points back — not just the two halves in
  isolation.
- Newborns start with an empty `SpatialMemory`, same hard rule as every
  other acquired-memory type in this project.

**Still open, honestly:** this wiring makes the bias *perceivable* and
*learnable* in the real population — it does not, by itself, prove any
particular brain architecture has actually learned to exploit it over a
real run. That's a follow-up experiment (do founders' return-to-known-
food-source rate increase over generations/ticks?), not a claim this
commit makes. `checkpoint_b3_brain_loop.rs` and B5.2's `population.rs`
still don't call this — lower-stakes follow-up, since neither reports a
headline comparative finding the way B5.3 does.
