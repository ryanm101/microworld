# Benchmark Plan — Genesis Physical Cluster

Written before any hardware exists, so that once boards arrive,
execution is "follow this plan," not "figure out what to measure."
Nothing in this document has been run. All numbers are TBD.

Each benchmark below reuses `platform-api`'s existing trait boundaries
(`Transport`, `Storage`, `Clock`) and Phase A/B's existing crates —
`SPEC-physical-deployment.md`'s own Code Style section is explicit that
this phase should not introduce new abstractions, only real
implementations of what's already designed.

## 1. SRAM usage per subsystem

**What:** Peak and steady-state internal SRAM consumption, broken down
by: platform/networking stack, consensus (`crates/consensus`), tick
clock (`crates/world-clock`), persistence (`crates/persistence`), and —
once Phase B's simulation content is also ESP32-side — geography/
ecology/biology/senses/motor/brain/memory.

**How:** ESP-IDF's heap-tracing/`heap_caps_get_info` tooling, invoked
from the real `platforms/esp32` binary while running the same workload
Phase A/B already proves on Linux (e.g. the `make demo` scenario, or a
Phase B population run once that's ported). Record via
`benchmarks/memory/` (new, this task's own deliverable).

**Pass/fail:** Not pass/fail — this is measurement. The "budget" to
compare against is `SPEC-infrastructure.md`/`SPEC-survival-learning.md`
§32's planning numbers (e.g. ~512 KiB for geography/ecology, ~3 MiB for
individuals/brains). A result exceeding budget is a valid, important
finding to report back to those specs, not something to hide.

## 2. PSRAM usage per subsystem

**What/How:** Same as #1, for PSRAM (8 MiB on the ESP32-S3 N16R8
target), since Phase A/B's planning explicitly assumed most simulation
state lives in PSRAM.

**Pass/fail:** Same framing as #1 — report, don't force a pass.

## 3. ESP-NOW + concurrent Wi-Fi throughput/latency

**What:** Message throughput and round-trip latency over real ESP-NOW
between boards, measured both with and without a concurrent Wi-Fi
connection active (the gateway role), to test the source spec's "both
mechanisms share the physical radio" assumption under real conditions —
including whether Wi-Fi scanning/reconnection destabilizes ESP-NOW
delivery, which the source spec explicitly calls out as a risk.

**How:** Reuse `crates/protocol`'s `Envelope` and `crates/transport`'s
reliable-delivery layer (already built and tested against simulated
transport in Phase A) running over the real ESP-NOW `Transport` impl
from `tasks/todo-physical-deployment.md`'s HW1.3. A USB logic analyser
(recommended BOM tier) would allow more precise timing than
software-only timestamps.

**Pass/fail:** Compare against the test profiles already defined in
`SPEC-infrastructure.md` §8.2 (max packet payload 250B/1470B, 0-10%
loss, 1-100ms latency) — these were explicit "test profiles, not
guaranteed ESP-NOW performance" when written; this benchmark is what
turns them into either confirmed or corrected numbers.

## 4. MicroSD write latency

**What:** Write latency/throughput for realistic checkpoint-sized and
incremental-snapshot-sized payloads (Phase B's checkpoint format,
already built and tested on Linux filesystem storage).

**How:** Reuse `crates/persistence`'s existing checkpoint
serialization, writing through the real MicroSD `Storage` impl
(HW1.4) instead of the Linux filesystem impl.

**Pass/fail:** Report the real numbers; there's no pre-committed target
since the source spec never set one for MicroSD specifically — this
benchmark establishes the baseline the project didn't have before.

## 5. Physical power-loss recovery

**What:** What the recovery journal (already built in Phase A, proven
against *simulated* interrupted writes) actually recovers when power is
cut mid-write on a *real* device.

**How:** Cut power via the regulated 5V supply (required BOM tier) at a
randomized point during an active checkpoint write, across repeated
trials (document the trial count — more trials, more confidence). A
small UPS (recommended tier) would allow more controlled/repeatable
cut timing than a bare power-supply disconnect.

**Pass/fail:** Explicitly NOT "zero loss" as a pass bar unless
genuinely demonstrated — `SPEC-physical-deployment.md`'s own Boundaries
forbid claiming that prematurely. The actual deliverable is an honest
characterization: what tick/state is recovered vs. lost, and whether
that matches or contradicts Phase A's simulated-fault-injection test
results.

## 6. Hardware replacement procedure walkthrough

**What:** A real, physical execution of pause → checkpoint → swap
board → restore → resume (source spec §12.1), timed and logged.

**How:** Use a spare board (recommended BOM tier) as the replacement
target; reuse Phase A's existing pause/checkpoint/restore/resume
protocol and incarnation-fencing logic (`crates/consensus`) unchanged —
this benchmark is about whether the *existing* logic actually works
physically, not new logic.

**Pass/fail:** The replacement board correctly assumes the replaced
region's identity/state, and the old incarnation is fenced out if it
attempts to rejoin — both already have automated tests against
simulated/containerized scenarios in Phase A; this is the physical
confirmation.
