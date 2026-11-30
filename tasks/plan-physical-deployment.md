# Implementation Plan: Genesis — Physical ESP32 Deployment

Covers `SPEC-physical-deployment.md`. **Every task below is blocked** —
this plan exists so execution is just "follow the plan" once hardware
arrives, not "figure out what to do." Nothing here is implementable yet.

## Overview

Validate that the shared simulation/infra engine (built and proven on
Linux containers + build-only ESP32 cross-compilation in Phase A/B)
actually runs on physical ESP32-S3 hardware: flash real firmware, bring
up ESP-NOW + Wi-Fi concurrently, measure real SRAM/PSRAM/flash usage,
test physical power loss/recovery, execute the hardware-replacement
procedure, and benchmark radio/storage under real fault conditions.

## Architecture Decisions

- No new abstractions. `platform-api`'s `Transport`/`Storage`/`Clock`
  traits already exist (Phase A); this spec fills in their real ESP32
  implementations (currently a build-only stub target).
- Measurement is the deliverable — `docs/hardware/` results are
  authoritative over any planning-stage budget number in earlier specs,
  per `SPEC-physical-deployment.md`'s own Boundaries.
- Nothing here may claim a result it hasn't measured. In particular:
  "zero-loss recovery" and "cross-platform deterministic replay" must
  not be claimed until physically demonstrated (explicit project rule).

## Blocking Dependency

**Hardware acquisition.** See `docs/hardware/procurement-checklist.md`
for the exact BOM and current have/need status. As of this plan's
writing: **nothing on the BOM is confirmed in hand.** No task below can
start until at minimum the "Required" BOM tier is acquired.

## Task List

### Phase HW1: Board Bring-Up
- [x] HW1.1 Confirm exact ordered board variant — **done, 2026-11-30**:
      YD-ESP32-S3-N16R8 (Micro Robotics), per
      `docs/hardware/procurement-checklist.md`. Remaining sub-item
      (verify actual usable flash/PSRAM as reported by a real board)
      still blocked on board purchase.
- [ ] HW1.2 Flash one board with the existing ESP32 cross-compile build
      via `make flash NODE=1` (Makefile target doesn't exist yet —
      building it is itself part of this task, but can't be tested
      without a board) — **blocked on: ≥1 ESP32-S3 board, USB
      power/data cable**
- [ ] HW1.3 Implement real ESP-NOW `Transport` behind `platform-api`
      (currently a build-only stub) — **blocked on: ≥2 ESP32-S3 boards**
      (need two to actually exchange a packet)
- [ ] HW1.4 Implement real MicroSD `Storage` behind `platform-api`
      (currently a build-only stub) — **blocked on: ≥1 ESP32-S3 board,
      3.3V MicroSD interface, high-endurance MicroSD card**

### Checkpoint HW1
- [ ] At least 3 boards flashed and communicating over real ESP-NOW,
      Wi-Fi concurrently active on at least one (Success Criterion 1)
      — **blocked on: ≥3 ESP32-S3 boards, powered USB hub + 5V supply**

### Phase HW2: Distributed Behavior on Real Hardware
- [ ] HW2.1 Run the existing `openraft`-based consensus (Phase A) on
      physical boards instead of Linux containers/in-process simulation
      — **blocked on: Checkpoint HW1**
- [ ] HW2.2 Verify checkpoint format round-trips Linux ↔ ESP32 (write a
      checkpoint on Linux, restore it on a physical board, or vice
      versa) — **blocked on: HW1.4**
- [ ] HW2.3 Execute the hardware-replacement procedure (§12.1) on a real
      board: pause, checkpoint, swap physical hardware, restore, resume
      — **blocked on: ≥1 spare ESP32-S3 board (recommended BOM tier),
      Checkpoint HW1**

### Checkpoint HW2
- [ ] Raft/tick authorization runs correctly on physical hardware
      (Success Criterion 2); checkpoint format confirmed portable
      (Success Criterion 3); hardware replacement executed and verified
      at least once (Success Criterion 6)

### Phase HW3: Measurement
- [ ] HW3.1 Measure internal SRAM usage per subsystem, compare against
      Phase A/B's planning budgets, flag discrepancies back to those
      specs — **blocked on: Checkpoint HW1**
- [ ] HW3.2 Measure PSRAM usage per subsystem, same comparison —
      **blocked on: Checkpoint HW1**
- [ ] HW3.3 Benchmark ESP-NOW + concurrent Wi-Fi throughput/latency under
      real radio conditions — **blocked on: Checkpoint HW1, and ideally
      a USB logic analyser (recommended BOM tier) for accurate timing**
- [ ] HW3.4 Benchmark MicroSD write latency — **blocked on: HW1.4**
- [ ] HW3.5 Physical power-loss test: cut power mid-write, verify what
      the recovery journal actually recovers vs. what Phase A/B claimed
      — **blocked on: HW1.4, and a controllable power source (the
      regulated 5V supply, required BOM tier, is sufficient for a crude
      cut; a small UPS, recommended tier, would allow more controlled
      repeated testing)**

### Checkpoint HW3 (= Phase complete)
- [ ] SRAM/PSRAM usage measured and documented (Success Criterion 4)
- [ ] Physical power-loss behavior understood and documented, including
      honestly reporting any gap vs. earlier claims (Success Criterion 5)
- [ ] All of `SPEC-physical-deployment.md`'s Success Criteria 1–6
      addressed with real measurement evidence, not assumption

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Hardware never gets purchased, this phase stalls indefinitely | High | Not this plan's problem to solve — flagged clearly in `docs/hardware/procurement-checklist.md`; plan is ready to execute the moment hardware lands |
| Board variant actually received differs from the planned N16R8 | Medium | HW1.1 is explicitly first — confirm variant before any memory-budget-sensitive work (HW3.1/HW3.2) proceeds |
| Measured SRAM/PSRAM usage exceeds Phase A/B's planning budgets | Medium | Explicitly expected as a possible outcome, not a failure — flag back to those specs' Open Architectural Decisions rather than fudging the measurement |
| Power-loss testing damages a board or SD card | Low | Use the spare board/spare MicroSD (recommended BOM tier) for destructive-leaning tests, not a board actively needed elsewhere |

## Open Questions

(Carried from `SPEC-physical-deployment.md`'s own Open Questions —
unresolved until hardware exists.)

- ~~Exact ordered board variant confirmation~~ — resolved 2026-11-30,
  see HW1.1.
- Whether a UPS/small battery backup is acquired before or after
  initial power-loss testing — affects how realistic early tests are.
- No further technical decisions should be finalized against
  assumed-but-unmeasured specs until boards are in hand — this plan
  itself should not be treated as final until HW1.1 confirms the
  variant.
