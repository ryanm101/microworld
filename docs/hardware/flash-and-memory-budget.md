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

Doing that math (see the new
`founder_population_worst_case_fits_the_esp32_s3_psram_budget` test,
currently failing on purpose):

- One individual's Q-table at the current default cap
  (`max_q_table_entries: 2_000`), worst case, on the ESP32's real
  32-bit `usize`: **~437 KiB** (three structures hold one entry each per
  (state, action) pair now, not two — `q_values`, `last_written_at`,
  and `write_order`, the `BTreeSet` added this session for O(log n)
  eviction; the old test's comment and formula predate that and were
  updated alongside this doc).
- `region-node`'s `FOUNDERS_PER_REGION = 20` × that footprint: **~8.5 MiB**
  — **more than the entire 8 MiB PSRAM budget, from Q-tables alone**,
  before geography data, the in-memory Raft log, network buffers, the
  ESP-IDF/Rust runtime, or any population growth from reproduction
  (not yet wired into region-node's live loop, but planned — see
  `tasks/`).

This is not a future risk. It's the **current** configuration, and it
doesn't fit. Something has to give before this runs on real hardware:

- Lower `max_q_table_entries` (less learned state per individual, more
  population headroom), and/or
- Lower the per-region founder count for embedded deployments
  specifically (region-node already takes `FOUNDERS_PER_REGION` as a
  compile-time constant, not a CLI flag — would need to become
  configurable if ESP32 is meant to run a smaller population than the
  Linux dev cluster), and/or
- Accept that the ESP32 build runs a deliberately smaller simulation
  than the Linux cluster and document that explicitly, rather than
  assuming parity.

This is a product/scientific trade-off (how much per-individual learning
capacity vs. how many individuals), not a pure engineering call — left
for an explicit decision rather than silently picked here. Whichever
way it's resolved, update both the test's asserted numbers and this
document in the same change, so they can't drift apart again.

## Summary of what changed this session vs. what's still a decision

| Item | Status |
|---|---|
| Per-write-reopen flash/CPU churn | Fixed (persistent file handle) |
| Unbounded durable log file growth | Fixed (compaction on purge) |
| Every-write fsync cost on flash-backed storage | Mitigation shipped (`FsyncPolicy`), not yet tuned to a real card's numbers (blocked on HW3.4) |
| Crash-safety of batched fsync | Fixed (truncated-trailing-record tolerance) |
| Replay snapshots writing to embedded storage by default | Already safe (opt-in, `None` by default) — just don't turn it on for real boards |
| Population × Q-table exceeding the 8 MiB PSRAM budget | **Open — needs an explicit decision**, see `founder_population_worst_case_fits_the_esp32_s3_psram_budget` |
