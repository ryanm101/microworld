# Procurement Checklist — Genesis Physical Cluster

Bill of materials per the source specification §6.2. Everything below
is marked **need to buy** — no evidence exists in this project of any
item being in hand. Update this file (not any code) the moment
something is actually acquired.

## Required

| Item | Qty | Have? |
|---|---|---|
| ESP32-S3 development board | 6 | Need to buy |
| USB power/data cable | 6 | Need to buy |
| Powered USB hub, minimum 7 ports | 1 | Need to buy |
| Compatible regulated 5V power supply | 1 | Need to buy |
| 3.3V-compatible MicroSD interface | 6 | Need to buy |
| 32GB high-endurance MicroSD card | 6 | Need to buy |
| Pack of Dupont jumper wires | 1 | Need to buy |

## Recommended

| Item | Qty | Have? |
|---|---|---|
| Breadboard, for development | 6 | Need to buy |
| Spare compatible ESP32 | 1 | Need to buy |
| Spare MicroSD interface | 1 | Need to buy |
| Spare MicroSD card | 2 | Need to buy |
| USB logic analyser | 1 | Need to buy |
| USB power meter | 1 | Need to buy |
| Small UPS, for the cluster | 1 | Need to buy |

## Optional

| Item | Qty | Have? |
|---|---|---|
| SSD1306 OLED display | 6 | Need to buy |
| RGB status LED | 6 | Need to buy |
| Physical maintenance button | 1 | Need to buy |
| Acrylic or wooden mounting plate | 1 | Need to buy |
| Ventilated enclosure | 1 | Need to buy |
| Mounting spacers | assorted | Need to buy |
| Resistors | assorted | Need to buy |

## Open decision blocking finalization

**Exact ordered board variant is unconfirmed.** The target is
ESP32-S3 N16R8 (16MB flash / 8MB PSRAM), but no board has actually been
ordered yet. Per the source spec: confirm the *exact* variant received
— not just the listing name — including actual usable flash/PSRAM as
reported by the board itself, before finalizing any memory budget or
GPIO assignment in `SPEC-physical-deployment.md`'s downstream tasks
(HW1.1 in `tasks/todo-physical-deployment.md`).

## Minimum viable purchase to unblock Phase HW1

Per `tasks/plan-physical-deployment.md`'s Checkpoint HW1, the smallest
purchase that unblocks *any* implementation work is:

- 3× ESP32-S3 board (minimum for the ESP-NOW multi-board smoke test)
- 3× USB power/data cable
- 3× 3.3V MicroSD interface + high-endurance MicroSD card
- 1× powered USB hub + regulated 5V supply

The full 6-board cluster, spares, and benchmarking tools (logic
analyser, power meter, UPS) can follow once the minimum setup proves
the approach works.
