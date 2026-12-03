# Implementation Plan: Wiring Real Cross-Region Migration

## Overview
Wire the existing, fully-tested-in-isolation `migration` crate
(`MigrationCoordinator`, `attempt_boundary_crossing`, the
consensus-backed transaction FSM) into `region-node`'s live tick loop,
so individuals can actually cross region boundaries instead of being
silently blocked.

## Architecture Decisions
- Migration gets its own transport channel (second UDP port), never
  shares Raft's `NetworkShared`/`ReliableChannel` instance.
- Neighbor terrain is regenerated locally (pure function of seed +
  RegionId), never fetched over the network.
- `transport::SimulatedTransport` (already proven by `consensus::
  network`'s own tests) is the primary verification tool for the
  transaction FSM — faster and more deterministic than live podman
  verification, which is a secondary, optional final check.

## Task List
Full breakdown: `tasks/todo-colonization-and-migration.md` (Phases
M1-M6). M4.2 (the two-node `SimulatedTransport` proof) is the hardest
and most important task — budget real time for it.

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| Modifying Raft's `NetworkShared` to multiplex migration traffic breaks consensus | Critical | Explicitly out of scope — build a second, independent channel instead |
| Migration payload encoding diverges from checkpoint encoding, two formats to maintain | Med | Reuse `persistence::IndividualRecord` + postcard directly, no new type |
| Restart mid-transaction duplicates or loses an individual | Critical | `MigrationCoordinator`'s own idempotent-step design already prevents this — prove it (M4.3), don't just assume it |

## Open Questions
- Exact migration-channel port numbering scheme — implementer's
  choice, document it in the CLI flag's own help text.
- Whether to attempt live podman multi-container verification at all,
  given the in-memory `SimulatedTransport` proof already covers the
  real transaction logic — implementer's call, but the final report
  must say honestly which was done.
