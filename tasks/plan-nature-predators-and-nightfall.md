# Implementation Plan: Genesis — Day/Night, Predators, Shelter's Second Purpose

Covers `SPEC-nature-predators-and-nightfall.md`. Tracked as its own
track, same convention as the prior two specs' plan/todo pairs.

## Overview

Add a pure day/night function, real (non-learning) predator entities
that hunt at night and attack via the existing `social::inflict_injury`
path, and give terrain's existing thermal-buffer coefficient a second
job (predator concealment) plus a real night-rest energy benefit —
closing this session's very first "fear from predator death" design
intention.

## Architecture Decisions

- Day/night is a pure function of tick, reusing `DAILY_TICKS` — no new
  persisted state.
- Predators are plain world data (position, alive/despawned), never
  routed through `Brain`/`ActionKind` — an environmental hazard, not a
  second studied population.
- Predator damage reuses `social::inflict_injury` directly — no new
  damage function, no parallel mechanic to `Strike`'s existing path.
- Default hypothesis: reuse `thermal_buffer_coefficient` for predator
  concealment too, rather than inventing a second number without a
  concrete reason two terrains should diverge.

## Task List

Tasks recorded in full in `tasks/todo-nature-predators-and-nightfall.md`.

### Phase N1: Day/Night + PredatorGrid Foundation (Success Criteria 1, 2)
- [ ] N1.1 Pure day/night function (reuses `DAILY_TICKS`)
- [ ] N1.2 `ecology::PredatorGrid` — real entities, spawn/despawn/move,
      bounded and deterministic (sibling to `FireGrid`'s shape)

**Checkpoint N1:** real tests prove deterministic day/night and a
real, bounded, moving predator population.

### Phase N2: Real Attacks and Shelter's Second Purpose (Success Criteria 3, 4, 5)
- [ ] N2.1 Live wiring: predator movement/attack each tick, routed
      through the existing `social::inflict_injury`
- [ ] N2.2 Shelter reduces attack success (reusing or extending the
      thermal coefficient, per Open Questions) + real night-rest
      energy reduction
- [ ] N2.3 `chronicle::DeathCause::Predation`, tagged from the real
      attack fact, not inferred after the fact

**Checkpoint N2:** real end-to-end tests — a predator-adjacent
individual at night takes real damage; well-buffered terrain
measurably reduces attack success and night-rest energy drain; a fatal
attack produces a real, correctly-tagged `DeathCause::Predation`.

### Phase N3: Final Review (Success Criterion 6)
- [ ] N3.1 Architectural review: no new `ActionKind`, predators never
      touch chronicle, damage never bypasses `inflict_injury`

**Checkpoint N3 (spec done):** honest tally of all 6 Success Criteria.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Predator damage is too harsh/frequent and collapses survival, same class of regression tool-gating and Strike injury both caused earlier this session | Medium | Measure against the real survival test before locking in spawn density/damage magnitude, same discipline as those two prior fixes — don't guess and ship |
| Founders never learn to avoid predators or seek shelter at night (same "food/energy gap"-class finding as tool-use/communication/fire-starting) | Medium | Report honestly if observed; this spec's job is a real mechanism, not a guaranteed learned response |
| Predator movement logic accidentally becomes a second learning system over time (scope creep) | Low | Keep it a fixed, simple, documented deterministic rule from the start — explicitly never route it through `Brain` |

## Open Questions

Carried from `SPEC-nature-predators-and-nightfall.md`'s own Open
Questions — not re-litigated here: spawn trigger/density/sensing
range, shared-vs-separate shelter coefficient, despawn-vs-dormant at
dawn, one-predator-per-target-vs-many.
