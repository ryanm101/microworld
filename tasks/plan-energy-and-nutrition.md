# Implementation Plan: Energy-Capacity Nutrition Model and Real Cooperative Sharing

## Overview
Replace the dual hunger/energy starvation-damage model (root cause of
most `DeathCause::Unknown` deaths) with a two-tier model: food governs
a `energy_capacity` ceiling; `Rest`/shelter only ever refill current
`energy` up to that ceiling. Also makes `carried_resources` real for
the first time, so cooperative sharing can actually prevent starvation.

## Architecture Decisions
- `energy_capacity` lives on `BiologicalState` (biology crate), same
  place `health`/`hunger`/`energy` already live — not a new type.
- Depletion/restoration reuse `metabolism::DeficitCurve`'s existing
  shape and `Ingest`'s existing consumption pipeline — no new curve
  family, no new action kind.
- `carried_resources`'s surplus-deposit and conversion-to-capacity
  logic lives in `simulation-core`/`social`, matching where `Ingest`
  and `transfer_resources` already live.

## Task List
Full breakdown: `tasks/todo-energy-and-nutrition.md` (Phases E1-E5).

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| Removing `Exhaustion`'s direct-kill path changes survival-margin calibration | High | Re-run the existing 2,500-tick, 5-seed survival test after each phase, same discipline this project already follows |
| Postcard schema change for `energy_capacity` breaks old checkpoints | Med | Follow `held_object`'s exact versioned-conversion precedent |
| Surplus/conversion thresholds picked wrong could make sharing pointless or overpowered | Med | Document as explicit placeholders; defer fine calibration to a follow-up measured sweep |

## Open Questions
- Exact "immediate need" surplus-deposit rule (E4.1) — implementer's
  judgment call, documented as a placeholder.
- Whether `DeathCause::Exhaustion` is kept for some other reachable
  condition or effectively retired — implementer's judgment call,
  documented explicitly either way (do not silently delete without
  checking narration/frontend call sites).
