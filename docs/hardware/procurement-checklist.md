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

## Board variant — confirmed 2026-11-30

**YD-ESP32-S3-N16R8** (distributed by Micro Robotics PTY LTD; vendor
user guide saved at `ESP32-S3-N16R8_User_Guide.pdf` in the repo root).
Module: ESP32-S3-WROOM-1. Confirmed specs from the vendor guide: 384 KB
ROM, 512 KB SRAM (fixed by the S3 silicon, independent of module
variant), 16 KB SRAM in RTC, 8 MB octal SPI PSRAM, 16 MB SPI flash,
dual Type-C USB (one direct ESP32-S3 USB/JTAG, one CH343P USB-to-UART
bridge for flashing/console).

**Important for GPIO/wiring planning:** GPIO35, GPIO36, and GPIO37 are
used internally for SPI flash/PSRAM communication on this module and
are **not available** for external use — already reflected in the
budgets/notes this project has been working from, now confirmed against
the real vendor documentation rather than the generic datasheet.

This resolves the "exact board variant unconfirmed" blocker that was
here and in `tasks/plan-physical-deployment.md`'s HW1.1 — still blocked
on actually *owning* the boards, not on which variant to order.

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
