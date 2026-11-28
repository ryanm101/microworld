# Historical replay (W5)

Reconstructs observational state from a regional checkpoint file,
strictly read-only, without touching the live running world. Describes
the code as it exists today.

## What's actually implemented

### `persistence::load_checkpoint_readonly` (`crates/persistence/src/replay.rs`)

The core primitive: given a file path, calls `std::fs::read` (the only
filesystem call in this function — there is no write path anywhere in
it) and decodes the bytes via the existing `Checkpoint::from_bytes`
(checksum-verified, same as every other checkpoint read in this
project). Errors are a clean `Result`, never a panic:

- Missing file → `ReplayError::Io`
- Corrupted/truncated bytes or a bad checksum → `ReplayError::Decode`

Non-mutation is proven, not just asserted: a test writes a checkpoint
file, records its byte content and mtime, replays it five times, and
asserts both are byte-for-byte unchanged afterward. A second test
proves replaying a frozen snapshot has zero effect on a *different*,
concurrently-advancing "live" checkpoint file — the property that
actually matters for a real deployment (an operator replaying old
history must never be able to interfere with the world that's still
running).

### `GET /worlds/:world_id/replay/:region_id/:tick` (`applications/observatory-api/src/replay.rs`)

Looks up `{checkpoint_dir}/world-{id}/region-{id}/tick-{tick}.bin` and
returns a JSON summary: `world_id`, `region_id`, `captured_tick`,
`schema_version`, and (only for a population-schema checkpoint) a
`population` array of `{id, region, age_ticks, health, alive,
generation}` per individual — decoded via the existing
`Checkpoint::decode_population`, not a new parallel decode path.

**Path safety:** `world_id`/`region_id`/`tick` are parsed as `u64`
*before* any path is constructed, then re-stringified from the parsed
integer. The client's raw string is never substituted into a filesystem
path — a traversal-shaped segment (`../../etc`) fails the `u64` parse
and never reaches `std::fs::read` as anything but a decimal number.
Verified by a dedicated test asserting the request is rejected, not
just that it "happens to fail."

**Scope limit, deliberate:** there is no archive-upload pipeline yet.
Checkpoints are produced locally by `region-node`/`genesis-cli` (Phase
A/B); nothing ships them anywhere centrally. This endpoint reads from
an operator-configured directory (`GENESIS_CHECKPOINT_DIR`, default
`./checkpoints`) — wherever an operator has made checkpoint files
available (a mounted volume, a manual copy), not from Postgres. A real
deployment would need a separate archival step before replay against
historical (as opposed to just-produced) checkpoints is useful; that
step doesn't exist yet.

### `GET /worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id`

Added for the individual-level view (W4.2/W4.3). Loads the same
checkpoint as the endpoint above (same path-safety rule applies to the
extra `individual_id` segment), decodes the population, and returns
full detail for one individual — vitals (health/hunger/thirst/energy/
temperature/pain/carried_resources), the full `Traits` set, brain
architecture (`Debug`-formatted, e.g. `"Tabular"`), and genealogy
(`generation`/`parent_a`/`parent_b`, all `null`/`0` for a founder). The
lookup itself (`replay::find_individual`) is a pure function over the
already-decoded population — unit-tested directly without any HTTP or
filesystem scaffolding, including the "id not present at this tick"
case, which returns `None` → the handler's `ApiError::NotFound` → a
clean 404 in the standard error shape, not a panic or an empty 200.

Memory contents (`associative_memory`/`spatial_memory`) are
deliberately **not** included — raw Q-table/memory-entry dumps aren't
meaningful to render as-is. A future pass could add a summarized view
(e.g. entry counts, strongest associations) if that's ever wanted.

Same non-mutation proof as the snapshot endpoint: an integration test
reads the checkpoint file's bytes before and after the HTTP request
and asserts they're identical.

## How to tweak this

| Behavior | Where |
|---|---|
| Checkpoint directory location | `GENESIS_CHECKPOINT_DIR` env var (`ApiConfig::checkpoint_dir`, default `./checkpoints`) |
| Checkpoint file naming convention | `replay::checkpoint_path` — `world-{id}/region-{id}/tick-{tick}.bin` |
| What fields appear in `IndividualSummary` | `replay::IndividualSummary` — currently a deliberately small observational subset (not the full `IndividualRecord`, which includes brain weights/memory contents not meaningful to render as a flat JSON summary) |

## Interface-driven design: audited, no new trait introduced

`load_checkpoint_readonly` is a single, simple filesystem read — there
is no second implementation this project needs to coexist with it (no
"replay from S3" vs. "replay from local disk" split exists yet). If a
second checkpoint-source backend is ever needed, that's the seam to
introduce a trait at; forcing one now would be speculative.
