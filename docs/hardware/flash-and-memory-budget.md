# Flash write endurance and PSRAM capacity budget (ESP32-S3-N16R8)

Real numbers for the two physical-hardware constraints that don't show
up in any Linux dev-host test: flash write endurance and the fixed
8 MiB PSRAM ceiling. Written before `tasks/plan-physical-deployment.md`'s
HW1.4 (the real MicroSD `Storage` implementation) exists, specifically
so that implementation starts from a reasoned budget instead of
discovering these limits via a crash or a worn-out card on real
hardware.

## Durable storage lives on the MicroSD card, not internal flash

Per `docs/hardware/procurement-checklist.md`, the plan is a 3.3V
MicroSD interface + a high-endurance MicroSD card per board — not the
module's own 16 MiB SPI NOR flash. This is the right call independent
of anything below: the internal flash holds the firmware image and
isn't designed for frequent small-write durability workloads the way a
card rated for continuous recording (dashcam/security-camera-style) is.
Nothing in this project's code currently writes to the internal flash
at runtime, and nothing should — `GenesisStorage`'s durable file should
always be pointed at the SD card's mount point once HW1.4 mounts one.

That said, "high-endurance" SD cards still have finite write endurance
(a real NAND cell count behind the controller's wear-leveling, not an
unlimited resource) — the question is how close the current code's
write pattern comes to mattering, not whether the medium is infinite.

## The real write-frequency numbers

Measured on a live 6-region cluster this session (`strace` on a running
`region-node` process, not estimated): at the cluster's steady-state
tick rate (~7-10 Raft-committed entries/sec per node), `append_durable_record`
was calling `fsync` roughly **48-50 times/sec per node**. Each `fsync`
is a real flush to whatever filesystem backs the path — on a Linux dev
host's SSD this is close to free; on SD-card-backed FAT, each one is a
real flash operation.

At that rate: ~4.3M fsyncs/day, ~1.6 billion/year, per node, forever,
for as long as the cluster runs. The actual bytes written per fsync are
small (a single postcard-encoded `ManagementCommand`, tens of bytes),
so raw data volume isn't the concern — the concern is call *frequency*
against a filesystem (FAT) that typically has to touch its own
metadata (FAT table, directory entry) on every write, not just a
log-structured append, which multiplies the real flash operations
per logical write well beyond the payload size.

### Fix already shipped: `FsyncPolicy`

`GenesisStorage::open_durable` still fsyncs on every write by default
— unchanged behavior, every existing test assumes it, and it's the
right choice for the current Linux deployment where fsync is cheap.
For write-endurance-constrained storage, use
`GenesisStorage::open_durable_with_fsync_policy(path, FsyncPolicy::EveryNWrites(n))`
instead: writes still always happen (`write_all` is unconditional), but
`fsync` only runs every `n`-th write, cutting real flash operations by
roughly `n`×.

This is deliberately *not* a general "turn off durability" switch. It's
specifically reasonable for this system because the Raft log is
replicated across 5 voters — if one node crashes and loses its last
`n - 1` unflushed writes, that's recovered automatically by replication
from the other voters, not a cluster-wide data loss, the way it would
be for a single-writer database. A crash mid-batch is also safe by
construction: `open_durable`'s replay tolerates exactly one incomplete
trailing record (the signature of a write that landed before the next
scheduled fsync, then got cut off) by discarding it and keeping
everything before it, while still failing loudly on corruption
anywhere else in the file — this is what actually makes batching safe
to turn on, not just "probably fine."

**No specific `n` is recommended here.** That depends on real card
write-latency numbers HW3.4 (benchmark MicroSD write latency, blocked
on HW1.4) hasn't produced yet. Pick `n` once that data exists, not
before.

### Replay snapshots: already correctly opt-in, keep it that way

`region-node --replay-snapshot-dir=` (used by the web observatory's
replay UI) defaults to `None` and must be explicitly passed to do
anything. Each snapshot write is the *entire* region's population —
~1.3 MiB in the live dev cluster — written every `--replay-snapshot-interval`
ticks (default 10). That's real, substantial write volume with no
value to a headless embedded node (there's no local display/web server
on the ESP32 to serve it to) — **do not pass `--replay-snapshot-dir` on
real hardware.** This needs no code change; the default is already
correct. Noted here so it stays correct when HW1.4 wires up a real CLI
invocation for the physical boards.

## PSRAM capacity: population growth has a hard ceiling, and it's lower than it looks

The ESP32-S3-N16R8 has 8 MiB of PSRAM (plus 512 KiB of internal SRAM,
which is small enough that it's effectively reserved for the Rust/ESP-IDF
runtime and stacks, not simulation state). The existing test
`crates/brain/tabular`'s `default_max_q_table_entries_worst_case_fits_an_embedded_ram_budget`
only checks that **one individual's** Q-table stays under 1 MiB — it
was never extended to check what happens at real population size.

Doing that math at the old default (`max_q_table_entries: 2_000`,
three structures per entry now, not two — `q_values`,
`last_written_at`, and `write_order`, the `BTreeSet` added this
session for O(log n) eviction): one individual's Q-table, worst case,
on the ESP32's real 32-bit `usize`, was **~437 KiB** — ×
`region-node`'s `FOUNDERS_PER_REGION = 20` founders came to **~8.5 MiB**,
**more than the entire 8 MiB PSRAM budget, from Q-tables alone**,
before geography data, the in-memory Raft log, network buffers, the
ESP-IDF/Rust runtime, or any population growth from reproduction (not
yet wired into region-node's live loop, but planned — see `tasks/`).

**Resolved:** lowered `max_q_table_entries` to **500** (see its doc
comment in `crates/brain/tabular/src/lib.rs`). 20 founders' worth of
Q-tables now comes to ~2.1 MiB — under half of PSRAM, by design, so
there's real headroom left for geography/consensus log/network
buffers and for population growth, not just enough to avoid an
immediate crash. Pinned by
`founder_population_worst_case_fits_the_esp32_s3_psram_budget_with_headroom`,
which asserts the population total stays under half of PSRAM, not just
under all of it.

This was a learning-capacity/population trade-off, not a pure
engineering call, and it was made explicitly rather than picked by
feel — raising `max_q_table_entries` back up (e.g. for a Linux-only
experiment that doesn't need to fit on real hardware) is fine, but
should re-run this same math first, not assume the old 2,000 was safe.

**Follow-up done:** `docs/experiments/*.md` were regenerated against
the new 500-entry default. Two of seven came out unchanged (the cap
change never mattered there); the rest changed, with the full
before/after reasoning (including which changes are actually
attributable to this default vs. an unrelated regeneration gap some of
those files already had) in that commit's message, not repeated here.

### `founders_per_region`/`max_q_table_entries` are runtime-configurable, not just compile-time constants

Picking one global default can't be right for every deployment —
a Linux-only experiment that doesn't need to fit on real hardware
shouldn't be stuck at the ESP32-sized population, and a real embedded
board might need an even tighter cap than 500 once real MicroSD/PSRAM
numbers exist. `region-node` takes both as CLI flags
(`--founders-per-region=`/`--max-q-table-entries=`, env var fallback
`GENESIS_FOUNDERS_PER_REGION`/`GENESIS_MAX_Q_TABLE_ENTRIES`), defaulting
to the 20/500 pair derived above if neither is set. On startup it
prints the real worst-case memory consequence of whatever it was
configured with (`PopulationConfig::log_memory_budget`) — informational,
not a hard gate, since a Linux dev host's RAM budget has nothing to do
with the ESP32-S3's 8 MiB ceiling and there's no single threshold this
binary could enforce correctly for every target it runs on. Re-check
this document's math by hand (or against real hardware numbers once
HW3.4 exists) before trusting a new combination on an actual board.

## Neighbor-terrain preloading (added after this document's original analysis)

`SPEC-colonization-and-migration.md`'s `insert_neighbor_terrain` (later
extended to water neighbors by the `--topology` deployment work)
preloads a real, full-density `RegionRuntime` for every direct
neighbor — real PSRAM, not accounted for anywhere above, since this
document's original Q-table analysis predates that feature entirely.

Measured, not guessed: `geography::Tile` is **32 bytes** (confirmed via
a real `std::mem::size_of` probe), so one full `RegionMap`
(`REGION_SIZE * REGION_SIZE` = 4,096 tiles) is exactly **128 KiB**.
`ForagingGrid`/`RawMaterialGrid`/`FireGrid` are real but small and
sparse (placement-probability-gated; `FireGrid` starts completely
empty at world-gen) — budgeted at a deliberately generous flat 40 KiB/
neighbor rather than measured exactly, since `RegionMap` alone already
dominates by more than 10x.

Worst-case neighbor count, computed from the real `WorldTopology`
graphs (not hand-counted): **3** for the original flat six-region grid
(a real land-adjacency-math worst case — a region can have North/
South/East/West all land-adjacent except at a literal grid edge) and
**2** for the diagram's ten-region continent/island world (every real
region there touches at most two others, land or water combined — a
real, measured property of that specific graph, not assumed). Either
way: `3 x 168 KiB ≈ 504 KiB` or `2 x 168 KiB ≈ 336 KiB`, both small
fractions of the ~5.9 MiB headroom the Q-table budget above already
reserved for exactly this kind of thing ("geography data, the in-memory
Raft log, network buffers... population growth"). Pinned by
`simulation_core::tests::neighbor_terrain_preloading_worst_case_fits_
the_esp32_s3_psram_budget_with_headroom`, which holds this to the same
half-PSRAM headroom standard (not the Q-table budget's own half) the
existing pinned test already uses.

**Not yet measured**: the `--topology=diagram` deployment's full
peer/migration-peer connectivity (every node registers all 9 others on
both channels) — real but small (a handful of `(NodeId, String)`
entries, not scaled by region size), not expected to matter, but not
precisely measured against `ReliableChannelConfig`'s fixed buffer
capacities either. Revisit if HW3.4's real benchmarks ever suggest
otherwise.

## Summary of what changed this session vs. what's still a decision

| Item | Status |
|---|---|
| Per-write-reopen flash/CPU churn | Fixed (persistent file handle) |
| Unbounded durable log file growth | Fixed (compaction on purge) |
| Every-write fsync cost on flash-backed storage | Mitigation shipped (`FsyncPolicy`), not yet tuned to a real card's numbers (blocked on HW3.4) |
| Crash-safety of batched fsync | Fixed (truncated-trailing-record tolerance) |
| Replay snapshots writing to embedded storage by default | Already safe (opt-in, `None` by default) — just don't turn it on for real boards |
| Population × Q-table exceeding the 8 MiB PSRAM budget | Fixed (`max_q_table_entries` 2,000 → 500; 20 founders now ~2.1 MiB, under half of PSRAM) |
| Experiment reports generated against the old 2,000-entry default | **Open** — not yet checked whether `docs/experiments/*.md` need regenerating |
| Neighbor-terrain preloading (flat6 and diagram topologies) vs. PSRAM budget | Measured and pinned: ~336-504 KiB worst case, comfortably fits the existing headroom |
| Full peer/migration-peer connectivity's real buffer cost on `--topology=diagram` | **Open** — believed negligible, not precisely measured |
