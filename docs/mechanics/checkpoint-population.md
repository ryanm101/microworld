# Population Checkpoint Schema (`crates/persistence`, B4.4)

Extends `SPEC-infrastructure.md`'s checkpoint format (A5.2) to carry
individual/brain/genome/memory state. Describes the code as it exists
today.

## What's actually implemented

- `Checkpoint`'s own Rust-level shape is **unchanged** since Phase A —
  still `{schema_version, checkpoint_id, world_id, captured_tick,
  payload: Vec<u8>}`. Nothing about A5.2's existing behavior changed.
- `schema_version` now distinguishes two payload conventions:
  - `INFRA_ONLY_SCHEMA_VERSION` (`1`) — `payload` is raw bytes, exactly
    what `Checkpoint::new` always produced (e.g. serialized
    `ManagementState`). Any checkpoint written by Phase A code remains
    byte-for-byte decodable; this path was not touched.
  - `POPULATION_SCHEMA_VERSION` (`2`) — `payload` is a serialized
    `RegionalPayload { management_state: Vec<u8>, population:
    Vec<IndividualRecord> }`, produced by the new
    `Checkpoint::new_with_population` constructor.
- `Checkpoint::from_bytes` accepts both versions (checksum-verified
  either way); `Checkpoint::decode_population()` only succeeds on a
  version-2 checkpoint — calling it on a version-1 checkpoint is a
  clean, explicit `NotAPopulationCheckpoint` error, never a guess at
  what the opaque bytes might contain.
- `IndividualRecord` per individual: `id`, `region`, `traits`
  (phenotype), `biology` (vitals), `genealogy: Option<...>` (`None` for
  founders), `brain` (architecture-tagged `BrainSnapshot`),
  `associative_memory`, `spatial_memory`.
- `TabularBrain::from_snapshot` is the real restore path for a tabular
  brain's `BrainSnapshot` — every learned Q-value round-trips exactly;
  eviction *recency order* does not (every restored entry is treated as
  written simultaneously), which only matters if the table is already
  at capacity at the moment of restore.

## What's deliberately NOT captured

- **No separate `genome` field.** `genome::Genome::from_traits`/
  `to_traits` are a lossless bijection with `biology::Traits`, so
  `traits` alone is sufficient to reconstruct a genome on demand — a
  second copy could only drift from it, never usefully differ.
- **`memory::WorkingMemory` is not checkpointed.** It's short-term,
  per-tick scratch context, not lifetime-accumulated state. Losing it
  across a checkpoint/restore cycle is an accepted scope limit.
- **A `RandomBrain`'s internal RNG position is not restored.** Its
  snapshot payload is empty by design (nothing learned to lose); a
  restored `RandomBrain` reseeds from the given seed and starts its
  random sequence over, which is fine since it's a stateless control.

## How to tweak this

- To checkpoint additional per-individual state later, add a field to
  `IndividualRecord` — it's additive by construction (new field, same
  `POPULATION_SCHEMA_VERSION`), as long as you're comfortable that
  existing version-2 checkpoints predating the new field won't have it
  (standard serde-additive-field caveats apply; bump to a new schema
  version instead if you need a hard compatibility break).
- To change what counts as "the genome" for recombination, see
  `docs/mechanics/genome.md` — this file only concerns what's
  *persisted*, not how traits are computed from genes.

## Interface-driven design: audited, no new trait introduced

Checkpoint encoding/decoding is a fixed wire-format concern — there's
no plausible case for two different `IndividualRecord` *shapes*
coexisting in one running world the way `Brain` implementations do.
