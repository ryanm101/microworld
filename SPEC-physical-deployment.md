# Spec: Genesis — Physical ESP32 Deployment

Depends on `SPEC-infrastructure.md` (the ESP32 target must already
cross-compile) and ideally `SPEC-survival-learning.md` (so there's real
simulation load to benchmark against, not just idle infra). Purely
operational/hardware — no new simulation content. Status: **not
started**, blocked on hardware acquisition (6x ESP32-S3 N16R8 boards +
BOM from the source doc §6.2).

## Objective

Validate that the shared simulation/infra engine actually runs on
physical ESP32-S3 hardware: flash firmware, bring up ESP-NOW + Wi-Fi
concurrently, measure real SRAM/PSRAM/flash usage against the budgets
assumed in earlier specs, test physical power loss and recovery, test
hardware replacement procedure, and benchmark radio/storage performance
under real (not simulated) network fault conditions. This spec exists to
convert "should fit in budget" assumptions into measured facts, or to
surface where the earlier specs' assumptions were wrong.

## Tech Stack

- ESP-IDF toolchain, `std` build (consistent with earlier specs'
  decision against `no_std`).
- MicroSD (high-endurance, per §6.2 BOM) for storage adapter testing.
- USB power meter + logic analyser for benchmarking (per §6.2).

## Commands

- `make flash NODE=<n>` — flash firmware to a connected board
- `make bench-esp32` — run the on-device benchmark suite and dump results
- `make power-loss-test` — scripted power-cut-and-recover test (manual
  trigger; cannot be fully automated without additional hardware)

## Project Structure

```
firmware/esp32-s3/        board-specific entry point, partitions, sdkconfig
platforms/esp32/            ESP-NOW transport, MicroSD storage, ESP-IDF
                          clock, embedded resource monitoring — fill in
                          the real implementations behind traits already
                          defined in SPEC-infrastructure.md
benchmarks/
  memory/                   SRAM/PSRAM usage per subsystem
  networking/                ESP-NOW + concurrent Wi-Fi throughput/latency
  storage/                   MicroSD write latency, power-loss behavior
docs/hardware/              measured results, board variant confirmation,
                          GPIO assignments, BOM reconciliation
```

## Code Style

N/A beyond existing workspace conventions — this spec is almost entirely
measurement, firmware glue, and documentation of results, not new
abstractions. Resist adding new traits here; implement the existing
`platform-api` traits (`Transport`, `Storage`, `Clock`) for ESP32 for
real, using the designs already specified.

## Testing Strategy

- On-device smoke tests: ESP-NOW send/receive between ≥3 boards;
  concurrent Wi-Fi + ESP-NOW does not destabilize cluster membership.
- Fault tests: physical power loss mid-write; verify recovery journal
  behavior matches `SPEC-infrastructure.md`'s claims (or documents where
  it doesn't yet).
- Benchmarks (not pass/fail tests): internal SRAM usage, PSRAM usage,
  tick execution duration, consensus latency, radio utilization — logged
  and compared against the planning budgets in earlier specs.

## Boundaries

- **Always:** measure before claiming a budget is met; document the
  confirmed board variant and exact usable memory before finalizing any
  GPIO/memory allocation; treat `docs/hardware/` results as the
  authoritative source over any planning-stage number in earlier specs.
- **Ask first:** any firmware change that could risk bricking a board
  (OTA partition layout, bootloader changes); any claim of "zero-loss
  recovery" before it's actually demonstrated (source doc §13.7
  explicitly forbids claiming this prematurely).
- **Never:** silently lower a memory/performance budget elsewhere in the
  project to make this spec's results look passing; skip physical
  power-loss testing because it's inconvenient; claim cross-platform
  deterministic replay (Linux vs. ESP32) without having tested it.

## Success Criteria

1. At least 3 physical ESP32-S3 boards communicate reliably over
   ESP-NOW, with Wi-Fi concurrently active on at least one.
2. The shared management protocol (Raft via `openraft`, tick
   authorization) runs correctly on physical hardware, not just in
   containers.
3. Checkpoint format from `SPEC-infrastructure.md` is confirmed portable
   between Linux and ESP32 (round-trip restore works across platforms).
4. SRAM/PSRAM usage is measured and documented against earlier specs'
   planning budgets, with discrepancies flagged back to those specs.
5. Physical power-loss behavior is understood and documented (what is
   actually recovered, not what was hoped to be recovered).
6. Hardware replacement procedure (§12.1) is executed and verified at
   least once on real boards.

## Open Questions

- Exact ordered board variant confirmation (source doc §6.1 flags this
  as unconfirmed) — must happen before finalizing memory budgets here.
- Whether a UPS/small battery backup (source doc §6.2 "recommended") is
  acquired before or after initial power-loss testing — affects how
  realistic early power-loss tests are.
- This spec is blocked until hardware is purchased; no further technical
  decisions should be finalized against assumed-but-unmeasured specs
  until boards are in hand.
