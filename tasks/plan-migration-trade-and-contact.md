# Implementation Plan: Trade and Leader-Mediated Inter-Population Contact

## Overview
Layers trade and leader-mediated friendly/adversarial contact
resolution on top of real migration attempts (from
`SPEC-colonization-and-migration.md`), using the formal elected
leader's own traits — never chronicle data — to decide the outcome.

## Architecture Decisions
- Population "mood" is a new, independent tally in `social`, never
  read from `chronicle::SocialDynamics` — mirrors the exact
  `social::election`/`chronicle::LeadershipWindow` separation this
  session already established, for the identical reason.
- Friendly/adversarial consequences reuse existing primitives
  (`transfer_resources`, `inflict_injury`) — no new damage or
  resource-transfer mechanism.

## Task List
Full breakdown: `tasks/todo-migration-trade-and-contact.md` (Phases
C1-C4). **Do not start until both `SPEC-colonization-and-migration.md`
and `SPEC-energy-and-nutrition.md` are implemented and committed** —
this spec's every mechanism depends on real migration attempts existing
and `carried_resources` actually carrying something worth trading.

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| Population-mood tally accidentally couples to chronicle | High (repeats a known architectural mistake pattern) | Mechanical dependency test (C1.1), re-verified at final review (C4.2) |
| Decision function never resolves adversarial in practice (miscalibrated) | Med | Statistical sweep required by C2.1's acceptance criterion, not just a single-case assertion |

## Open Questions
- Exact decision formula, no-leader fallback choice — both explicit
  implementer judgment calls per the spec's own Open Questions section.
