# Episodic Memory (`crates/memory::episodic`)

Bounded recollection of specific significant past experiences, per the
master spec's §23.4 shape. Describes the code as it exists today.

## What's actually implemented

- `Episode` is a discrete, dated record: `observation_signature`
  (`[f32; 8]`, the same `SensorySignature` type `AssociativeMemory`
  uses — reused, not duplicated), `action` (a raw `u8` action index —
  this crate has no dependency on `motor`, same reasoning as
  `brain-tabular` keying its Q-table on `action_index` rather than
  `ActionKind` directly), `outcome: f32`, `emotional_salience: f32`,
  `tick: u64`, and `relative_location` (the same `Location = (i32,
  i32)` type `SpatialMemory` uses).
- `EpisodicMemory::remember(episode)` always appends a new entry —
  unlike `AssociativeMemory`/`SpatialMemory`, which reinforce an
  existing entry in place when the same key recurs, episodes are
  distinct dated events, not a running value to update.
- Bounded by `EpisodicMemoryConfig::capacity` (default 16). At
  capacity, the entry with the lowest `emotional_salience` is evicted
  first, ties broken by oldest `tick`, then insertion order — fully
  deterministic given the same sequence of `remember` calls, same
  pattern as `SpatialMemory`'s weakest-first eviction.
- `emotional_salience` is clamped to `0.0..=1.0` on `remember`, same as
  every other bounded vital/memory value in this project.
- `most_salient()` returns the single strongest remembered episode, if
  any — `None` on an empty memory, not a panic.

## Configuration

`EpisodicMemoryConfig` — one field, `capacity` (default 16). Construct
a custom one to change how many episodes an individual can recall at
once.

## Interface-driven design: audited, no new trait introduced

Same reasoning as every other memory type here: there's exactly one
eviction policy and one memory shape today. If a future experiment
wants two different eviction strategies coexisting in one running
world, `evict_weakest`'s signature already isolates the policy from
everything else, so introducing a trait there would be localized.

## Not yet wired to any tick loop

Same status as `SpatialMemory` had before it was wired into decision-
making: `EpisodicMemory` exists and is fully tested in isolation, but
no tick loop in this project currently records episodes into one or
reads from one. Wiring a real tick loop to record, say, each
successful foraging event as an episode (and biasing some future
decision on `most_salient()`) is real follow-up work, not attempted
here.
