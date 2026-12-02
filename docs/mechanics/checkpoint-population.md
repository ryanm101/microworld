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
    Vec<IndividualRecord>, chronicle: RegionChronicleSnapshot }`,
    produced by `Checkpoint::new_with_population` (defaults
    `chronicle` to an honest empty snapshot) or
    `Checkpoint::new_with_population_and_chronicle` (the real derived
    chronicle state — SPEC-discovery-and-chronicle.md's checkpoint
    gap-closing task).
- `Checkpoint::from_bytes` accepts both versions (checksum-verified
  either way); `Checkpoint::decode_population()` only succeeds on a
  version-2 checkpoint — calling it on a version-1 checkpoint is a
  clean, explicit `NotAPopulationCheckpoint` error, never a guess at
  what the opaque bytes might contain.
- `IndividualRecord` per individual: `id`, `region`, `traits`
  (phenotype), `biology` (vitals), `genealogy: Option<...>` (`None` for
  founders), `brain` (architecture-tagged `BrainSnapshot`),
  `associative_memory`, `spatial_memory`, `held_object:
  Option<materials::MaterialProperties>` (Task D1.2 — what the
  individual is physically holding, if anything; never a `ToolKind`
  enum).
- `TabularBrain::from_snapshot` is the real restore path for a tabular
  brain's `BrainSnapshot` — every learned Q-value round-trips exactly;
  eviction *recency order* does not (every restored entry is treated as
  written simultaneously), which only matters if the table is already
  at capacity at the moment of restore.
- `RegionChronicleSnapshot` (SPEC-discovery-and-chronicle.md's
  checkpoint gap-closing task): population-level, not per-individual —
  `current_era: chronicle::Era`, `current_dynamics:
  chronicle::SocialDynamics`, `population_label:
  chronicle::PopulationLabel`, and the real, already-bounded
  `event_log: chronicle::EventLog`. Deliberately the *current computed
  values* only, never `chronicle::ResourceUsageWindow`/
  `chronicle::SelfNamingWindow`'s own raw rolling-window history —
  `region-node`'s `RegionPopulation::chronicle_snapshot` computes these
  fresh at each checkpoint-write instant from its live accumulator
  state. Honest limitation as of this task: `current_dynamics`'s
  interaction-count half is a real zero-interaction default (no live
  `social::InteractionHistory` call site in `region-node`'s tick loop
  yet) and `population_label` stays `PopulationLabel::Default` (no live
  `communication`/`social` call site feeds the naming window either) —
  only `current_era` (fed real `tool_assisted_hunt_succeeded` facts)
  and `current_dynamics.resource_inequality` (fed real
  `carried_resources()`) are backed by genuinely live per-tick data
  today.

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
  `POPULATION_SCHEMA_VERSION`). **Correction, verified directly while
  adding `held_object` (Task D1.2):** a bare `#[serde(default)]` on
  the new field is *not* sufficient on its own, unlike a self-describing
  format (JSON) where it is the standard trick. postcard's struct
  decoding has no "this field was absent" signal to trigger
  `#[serde(default)]` — decoding an old (pre-new-field) checkpoint
  directly into the updated struct fails with a generic "ran out of
  buffer" error instead of defaulting (confirmed by writing the naive
  version first and watching it fail this way). The actual fix: keep a
  private `<Type>V1` struct (and a matching `RegionalPayloadV1`) with
  the old field set, derive `Deserialize` (and `Serialize`, for tests
  that need to construct genuinely-old-shaped bytes) for it, add a
  `From<...V1> for ...` conversion defaulting the new field, and have
  `Checkpoint::decode_population` try the current shape first and fall
  back to the `V1` shape on failure (safe specifically because
  `Checkpoint::from_bytes` already verified the payload's CRC-32
  before `decode_population` runs, so a first-shape failure means "old
  shape," not "corrupt bytes"). See `IndividualRecordV1`/
  `RegionalPayloadV1` in `checkpoint.rs` for the concrete pattern — repeat
  it for the *next* additive field rather than assuming
  `#[serde(default)]` alone will work again. Bump to a new schema
  version instead if you need a hard compatibility break (dropping a
  field, changing a type, etc.) rather than an addition.
- The same pattern chains, not just repeats: adding `RegionalPayload`'s
  `chronicle` field (this task) renamed the shape that existed just
  before it (`management_state` + `population`, no `chronicle`) to
  `RegionalPayloadV2` and pointed `RegionalPayloadV1`'s own `From` impl
  at `RegionalPayloadV2` instead of directly at today's `RegionalPayload`
  — so a genuinely pre-`held_object` checkpoint now decodes via
  `RegionalPayloadV1 -> RegionalPayloadV2 -> RegionalPayload`, two
  conversions deep instead of one. `Checkpoint::decode_population`
  tries each shape from newest to oldest, falling back only on a
  checksum-verified decode failure. The *next* additive field should
  rename today's `RegionalPayload` to `RegionalPayloadV3` and repeat —
  each fallback struct is permanently frozen as a decode-only shim, never
  edited again once superseded.
- To change what counts as "the genome" for recombination, see
  `docs/mechanics/genome.md` — this file only concerns what's
  *persisted*, not how traits are computed from genes.

## Interface-driven design: audited, no new trait introduced

Checkpoint encoding/decoding is a fixed wire-format concern — there's
no plausible case for two different `IndividualRecord` *shapes*
coexisting in one running world the way `Brain` implementations do.
