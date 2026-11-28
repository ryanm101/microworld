# Task List: Genesis — Physical ESP32 Deployment

Index in `tasks/plan-physical-deployment.md`. Spec: `SPEC-physical-deployment.md`.

**Every task in this file is blocked on hardware acquisition.** None are
implementable in this environment. See
`docs/hardware/procurement-checklist.md` for what's missing.

---

## Phase HW1: Board Bring-Up

#### Task HW1.1: Confirm exact ordered board variant
**Description:** Confirm the physically purchased board is ESP32-S3
N16R8 (or document the actual variant if different) before any
memory-budget-sensitive work proceeds.
**Acceptance criteria:**
- [ ] Board variant documented in `docs/hardware/`, including exact
      flash/PSRAM capacity as reported by the board itself (not just
      the nameplate/listing)
**Verification:**
- [ ] Manual check: `espflash board-info` or equivalent against a real
      connected board
**Dependencies:** None (but blocked)
**Blocked on:** board purchase
**Files:** `docs/hardware/board-variant.md` (new)
**Estimated scope:** XS

#### Task HW1.2: Flash one board with the existing ESP32 build
**Description:** Add a real `make flash NODE=<n>` target and use it to
flash the Phase A/B ESP32 cross-compile output (currently build-only)
onto a physical board.
**Acceptance criteria:**
- [ ] `make flash NODE=1` flashes a connected board successfully
- [ ] The flashed firmware boots and produces expected serial output
**Verification:**
- [ ] Manual check: serial monitor shows successful boot
**Dependencies:** HW1.1
**Blocked on:** ≥1 ESP32-S3 board, USB power/data cable
**Files:** `Makefile`, `firmware/esp32-s3/*` (new)
**Estimated scope:** S

#### Task HW1.3: Implement real ESP-NOW `Transport`
**Description:** Fill in `platform-api::Transport` for ESP32 using
real ESP-NOW (currently a build-only stub with no real radio I/O).
**Acceptance criteria:**
- [ ] Two physical boards exchange a real `Envelope` over ESP-NOW
- [ ] Negative case: an unreachable/powered-off peer times out cleanly,
      doesn't hang the sender
**Verification:**
- [ ] Manual + scripted check across 2 physical boards
**Dependencies:** HW1.2
**Blocked on:** ≥2 ESP32-S3 boards
**Files:** `platforms/esp32/src/transport.rs` (new/filled in)
**Estimated scope:** M

#### Task HW1.4: Implement real MicroSD `Storage`
**Description:** Fill in `platform-api::Storage` for ESP32 using a real
MicroSD card (currently a build-only stub).
**Acceptance criteria:**
- [ ] A real checkpoint write/read round-trips correctly on physical
      MicroSD
- [ ] Negative case: a corrupted/removed card is detected, not silently
      treated as empty/valid
**Verification:**
- [ ] Manual check with a real board + card
**Dependencies:** HW1.2
**Blocked on:** ≥1 ESP32-S3 board, 3.3V MicroSD interface,
high-endurance MicroSD card
**Files:** `platforms/esp32/src/storage.rs` (new/filled in)
**Estimated scope:** M

### Checkpoint HW1
- [ ] At least 3 boards flashed and communicating over real ESP-NOW,
      with Wi-Fi concurrently active on at least one (Success
      Criterion 1) — **blocked on: ≥3 ESP32-S3 boards, powered USB hub
      (≥7 port), regulated 5V supply**

---

## Phase HW2: Distributed Behavior on Real Hardware

#### Task HW2.1: Run consensus on physical boards
**Description:** Run the existing `openraft`-based consensus (built and
proven in Phase A on Linux containers) on physical ESP32 hardware
instead.
**Acceptance criteria:**
- [ ] Leader election, tick authorization work correctly across
      physical boards, matching Phase A's container-based behavior
**Verification:**
- [ ] Manual + scripted multi-board test
**Dependencies:** Checkpoint HW1
**Blocked on:** Checkpoint HW1
**Files:** none new — exercises existing `crates/consensus`,
`crates/world-clock` against the real `platform-api` impls from HW1.3/HW1.4
**Estimated scope:** M

#### Task HW2.2: Verify checkpoint format portability Linux ↔ ESP32
**Description:** Write a checkpoint on Linux, restore it on a physical
ESP32 board (or vice versa); confirm byte-for-byte/schema compatibility.
**Acceptance criteria:**
- [ ] A Linux-produced checkpoint restores correctly on a physical board
- [ ] A board-produced checkpoint restores correctly on Linux
**Verification:**
- [ ] Manual cross-platform transfer + restore test
**Dependencies:** HW1.4
**Blocked on:** HW1.4
**Files:** none new — exercises existing `crates/persistence`
**Estimated scope:** S

#### Task HW2.3: Execute hardware-replacement procedure on real boards
**Description:** Pause the (physical) world, checkpoint, physically
swap one board for a spare, restore, resume — per source spec §12.1.
**Acceptance criteria:**
- [ ] Procedure completes with the replacement board correctly assuming
      the replaced region's identity and state
- [ ] Old board's incarnation is fenced per Phase A's existing fencing
      logic (`crates/consensus`'s incarnation fencing)
**Verification:**
- [ ] Manual, physical procedure walkthrough with real boards
**Dependencies:** Checkpoint HW1
**Blocked on:** ≥1 spare ESP32-S3 board (recommended BOM tier),
Checkpoint HW1
**Files:** `docs/hardware/replacement-procedure-log.md` (new — record
of the actual walkthrough)
**Estimated scope:** M

### Checkpoint HW2
- [ ] Raft/tick authorization runs correctly on physical hardware
      (Success Criterion 2)
- [ ] Checkpoint format confirmed portable (Success Criterion 3)
- [ ] Hardware replacement executed and verified at least once
      (Success Criterion 6)

---

## Phase HW3: Measurement

#### Task HW3.1: Measure internal SRAM usage
**Description:** Measure real SRAM usage per subsystem on a physical
board; compare against Phase A/B's planning budgets (§32 of the source
spec); flag any discrepancy back to those specs rather than silently
adjusting them.
**Acceptance criteria:**
- [ ] Measured values documented in `docs/hardware/`
- [ ] Any budget overrun explicitly flagged, with a note in the
      relevant earlier spec's Open Questions if it requires a design
      change
**Verification:**
- [ ] On-device measurement tool/output, recorded
**Dependencies:** Checkpoint HW1
**Blocked on:** Checkpoint HW1
**Files:** `benchmarks/memory/*` (new), `docs/hardware/measured-sram.md`
**Estimated scope:** M

#### Task HW3.2: Measure PSRAM usage
**Description:** Same as HW3.1, for PSRAM.
**Acceptance criteria:**
- [ ] Measured values documented; discrepancies flagged
**Verification:**
- [ ] On-device measurement, recorded
**Dependencies:** Checkpoint HW1
**Blocked on:** Checkpoint HW1
**Files:** `benchmarks/memory/*`, `docs/hardware/measured-psram.md`
**Estimated scope:** M

#### Task HW3.3: Benchmark ESP-NOW + concurrent Wi-Fi
**Description:** Benchmark real throughput/latency under concurrent
ESP-NOW + Wi-Fi load, per the source spec's "both mechanisms share the
physical radio" assumption — confirm or refute that assumption with
real numbers.
**Acceptance criteria:**
- [ ] Throughput/latency numbers documented for realistic
      cluster-sized traffic
- [ ] Any instability (dropped ESP-NOW during concurrent Wi-Fi
      scanning/reconnection) explicitly noted, not glossed over
**Verification:**
- [ ] On-device benchmark, recorded
**Dependencies:** Checkpoint HW1
**Blocked on:** Checkpoint HW1; a USB logic analyser (recommended BOM
tier) would materially improve measurement accuracy here
**Files:** `benchmarks/networking/*`
**Estimated scope:** M

#### Task HW3.4: Benchmark MicroSD write latency
**Description:** Measure real write latency/throughput for checkpoint
and incremental-snapshot-sized writes on physical MicroSD.
**Acceptance criteria:**
- [ ] Latency numbers documented for realistic checkpoint sizes
**Verification:**
- [ ] On-device benchmark, recorded
**Dependencies:** HW1.4
**Blocked on:** HW1.4
**Files:** `benchmarks/storage/*`
**Estimated scope:** S

#### Task HW3.5: Physical power-loss test
**Description:** Cut power mid-write on a real board; verify exactly
what the recovery journal (Phase A) actually recovers, documenting any
gap between this and earlier specs' recovery claims.
**Acceptance criteria:**
- [ ] At least N repeated power-cut trials (document N) with recorded
      outcomes (recovered / partial / lost) per trial
- [ ] No claim of "zero-loss recovery" unless genuinely demonstrated
      across repeated trials — per this spec's explicit Boundary
**Verification:**
- [ ] Physical trial log, recorded
**Dependencies:** HW1.4
**Blocked on:** HW1.4, a controllable power source (regulated 5V
supply, required tier, for a crude cut; a small UPS, recommended tier,
for more controlled repeated testing)
**Files:** `docs/hardware/power-loss-trial-log.md`
**Estimated scope:** M

### Checkpoint HW3 (= Phase complete)
- [ ] SRAM/PSRAM usage measured and documented (Success Criterion 4)
- [ ] Physical power-loss behavior understood and documented, honestly,
      including any gap vs. earlier claims (Success Criterion 5)
- [ ] All of `SPEC-physical-deployment.md`'s Success Criteria 1–6
      addressed with real measurement evidence
