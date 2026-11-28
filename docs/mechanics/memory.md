# Memory (`crates/memory`)

Three bounded memory types: working, associative, spatial
(SPEC-survival-learning.md §23). Describes the code as it exists today.

## What's actually implemented

### Working memory (`working.rs`)
A generic `WorkingMemory<T>` — a fixed-capacity FIFO ring buffer. Push
past capacity evicts the oldest entry. `T` is whatever the caller wants
to keep recently (a recent observation, action, etc.) — this crate
doesn't dictate the shape.

### Associative memory (`associative.rs`)
Maps a compact `SensorySignature` (`[f32; 8]`, deliberately *not* the
full 64-value `senses::Observation` — a summary worth remembering, not
a raw frame) to a learned `outcome: f32`.

- `observe(signature, outcome, tick)`: if an existing association is
  within `match_threshold` (Euclidean distance) of `signature`, its
  stored outcome is always updated to the new value (so `predict`
  always reflects the most recent observation) — but `strength` only
  **increases** by `reinforcement_amount` (capped at 1.0) if the new
  outcome is within `outcome_consistency_tolerance` of the previous
  one; otherwise `strength` **decreases** by the same amount (floored
  at 0.0). This is what makes `strength` track how *reliably* a
  signature predicts a given outcome, not just how often it's been
  observed — two signatures with equal exposure counts end up with
  different strengths if one was consistently followed by the same
  outcome and the other wasn't. Otherwise a new association is
  learned, evicting the weakest existing one first if at `capacity`.
- `decay()`: call once per tick to reduce every association's
  `strength` by `decay_per_tick` (floored at 0.0). Decay alone never
  removes an entry — only an eviction (triggered by a new, novel
  association arriving at capacity) does, and the eviction always picks
  the entry with the lowest `strength` (deterministic tie-break: oldest
  `last_used_tick`, then lowest insertion index — no randomness).
- `predict(signature)`: returns the learned outcome for the
  closest-matching signature within `match_threshold`, or `None`.

### Spatial memory (`spatial.rs`)
Same shape as associative memory, keyed by `Location = (i32, i32)`
instead of a signature, tracking `salience` instead of `outcome`.
`known_locations()` only ever yields the bounded set actually held —
this type structurally cannot leak "the whole map," because it never
stores more than `capacity` locations in the first place.

## Configuration

Each type takes a `*Config` struct at construction — nothing is a
hardcoded constant:

| Type | Field | Meaning | Default |
|---|---|---|---|
| `WorkingMemoryConfig` | `capacity` | max recent items kept | 8 |
| `AssociativeMemoryConfig` | `capacity` | max associations held | 64 |
| | `decay_per_tick` | strength lost per `decay()` call | 0.001 |
| | `reinforcement_amount` | strength gained (consistent) / lost (inconsistent) on match | 0.1 |
| | `match_threshold` | distance below which two signatures are "the same" | 0.05 |
| | `outcome_consistency_tolerance` | max outcome difference still counted as "consistent" | 0.15 |
| `SpatialMemoryConfig` | `capacity` | max locations held | 32 |
| | `decay_per_tick` / `reinforcement_amount` | same meaning as above | 0.001 / 0.1 |

**To make an individual forget faster:** raise `decay_per_tick` (both
associative and spatial). **To make an individual remember more at
once:** raise `capacity` (memory usage grows linearly with it — this is
also the "heritable-capacity-ready" field B3.4 asked for: nothing wires
it to the genome yet, but the field already exists to be wired in
later). **To make two similar-but-not-identical experiences count as
"the same" association:** raise `match_threshold`.

## Interface-driven design: audited, no new trait introduced

All three types are concrete structs, not trait implementations.
Audited whether a future experiment would plausibly want two different
*eviction policies* (not just different config values) coexisting for
the same memory type in one running world — e.g. comparing
weakest-first eviction against a different policy. No such comparative
experiment is in the current spec (§35.1's isolation/scarcity/
communication experiments are all about environment and population
parameters, not swapping memory architectures mid-world), so no trait
was introduced. If that changes, `evict_weakest()` in `associative.rs`
and `spatial.rs` is the natural seam — it's already a single private
method, not inlined into `observe`/`remember`.
