# SPEC: Colonization — Wiring Real Cross-Region Migration

## Origin

Directly answers "can the population colonise other regions?" The
honest answer today is no: `crates/migration` is a real, substantial,
fully-unit-tested subsystem (a two-phase-commit-style transaction FSM,
backed by real replicated consensus state) that has **zero call sites**
anywhere in `applications/`. This spec wires it into `region-node`'s
live tick loop. It is not a from-scratch build — most of the hard parts
already exist and are already tested in isolation; this is an
integration spec.

## What already exists (verified directly against the code)

- **Boundary legality**: `migration::attempt_boundary_crossing` — given
  a position, direction, and the destination region's terrain map,
  decides if a crossing is legal and where it lands. Real, tested,
  called today only by `simulation_core::resolve_movement` — which
  always fails this check live, because...
- **Neighbor terrain is never loaded.** Every `region-node` process
  only ever inserts its *own* `RegionRuntime` into its `regions:
  HashMap<RegionId, RegionRuntime>` (confirmed: every live and test
  constructor in `main.rs` does exactly one `regions.insert`).
  `advance_individual_one_tick`'s own doc comment says this
  explicitly: a crossing into a region the caller has no entry for is
  "simply not attempted." This is the first real gap to close — and a
  cheap one: `geography::generate_region`/`simulation_core::
  RegionRuntime::generate` are pure functions of `(seed, region_id)`,
  so **any node can regenerate any neighbor's terrain locally**,
  without needing to simulate that neighbor's live population. No
  terrain data needs to cross the network at all.
- **The transaction FSM**: `consensus::ManagementCommand` already has
  every state transition this needs — `RequestMigration` →
  `FreezeMigrationSource` → (payload sent) →
  `PrepareMigrationDestination` → `CommitMigration` →
  `ActivateMigrationDestination` → `FinalizeMigrationSource` — replicated
  through the same Raft log every node already participates in.
  `migration::MigrationCoordinator::drive_source`/`drive_destination`
  already drive both sides of this correctly and safely (every step
  re-checks real replicated state before advancing; an interrupted
  transfer stalls rather than silently corrupting). Real, tested, zero
  callers.
- **Payload transport**: `transport::ReliableChannel` already exists
  and is already running live in every `region-node` process today —
  but it is **fully owned by Raft's RPC layer**
  (`consensus::network::NetworkShared::pump_once` drains every message
  off it and silently drops anything that doesn't parse as an
  `RpcMessage`). Migration cannot share this channel without either
  teaching `NetworkShared` to route non-RPC bytes elsewhere, or (the
  approach this spec takes — see Decisions) giving migration its own
  channel.
- **Payload encoding**: `persistence::IndividualRecord` already
  captures everything needed to reconstruct a `SimIndividual`
  elsewhere (traits, biology, genealogy, brain snapshot, associative +
  spatial memory, held object) — it's what checkpointing already
  serializes. `region-node` already has a `SimIndividual →
  IndividualRecord` conversion function (used for checkpoint writes).
  This spec reuses both directly rather than inventing a second
  encoding.

## Decisions (interviewed with the user)

1. **A full-capacity destination still accepts migrants.**
   `carrying_capacity` today is a hard pre-check gate on *conception/
   birth* only (`RegionPopulation`'s reproduction path), not a
   mortality mechanic — there is no existing "accept then cull"
   behavior to reuse. Migration arrivals are **not** gated by
   `carrying_capacity` at all; an admitted migrant can push a region
   over it. "Capacity pressure sorts it out afterward" means the
   already-existing emergent dynamic (more mouths competing for the
   same finite `ForagingGrid` → real hunger/energy deficits → real
   starvation/exhaustion deaths), not a new mortality mechanic. This is
   a deliberate, documented asymmetry between births and migration, not
   an oversight.
2. **Migration gets its own transport channel**, not a shared one with
   Raft. Modifying `NetworkShared::pump_once`'s drop-on-parse-failure
   behavior to multiplex two message families on one channel is itself
   a real risk to an already-working, safety-critical Raft network
   path. A second `UdpTransport`/`ReliableChannel` bound on a second
   port (e.g. `--migration-bind`, reusing the same peer hostnames
   `--peer` already resolves) is more code but zero risk to consensus.

## Project Structure

```
crates/
  migration/
    coordinator.rs      existing — no changes expected
    boundary.rs          existing — no changes expected
    protocol.rs          existing — no changes expected
applications/
  region-node/
    (wiring only: a second UDP channel for migration payloads; neighbor
     terrain regenerated locally per the existing seed/RegionId scheme;
     drive_source/drive_destination called once per tick per in-flight
     transaction; accepted migrants inserted into the destination's
     live `individuals` Vec with no carrying_capacity check)
```

## Success Criteria

1. An individual that reaches the true edge of its region, walking
   toward a real neighboring region, triggers a real migration
   transaction — not silently blocked the way it is today.
2. The transaction completes end-to-end through real replicated
   consensus state and a real network transport: the individual
   disappears from the source region's live population and reappears,
   with its real biology/brain/memory state intact (not reset), in the
   destination region's live population.
3. A destination already at or above `carrying_capacity` still accepts
   a real migrant (Decision 1) — proven against real `RegionPopulation`
   state, not asserted by inspection.
4. A migration in flight survives a source or destination node
   restart (mid-transaction) without duplicating or losing the
   individual — reusing `MigrationCoordinator`'s existing idempotent-
   step design, proven against this project's real restart/incarnation
   handling, not newly invented.
5. Chronicle gains a real, narratable fact for this (`Event::
   IndividualMigrated` or similar) — read-only, same invariant every
   other chronicle event already keeps.
6. `make build && make test && make lint` clean; the existing 2,500-
   tick survival-margin test and the full consensus/migration test
   suites still pass.

## Boundaries

- **Not in scope**: wraparound/torus topology (the grid has real
  edges today; stays that way), any change to `RegionGridLayout`'s
  adjacency math, any change to `attempt_boundary_crossing`'s legality
  rules, multi-hop migration routing (only direct neighbor-to-neighbor
  moves — matches how `Move` already only ever steps one tile).
- **Never**: let a migration transaction bypass Raft's replicated
  decision state (no "just copy the bytes over and hope," which is
  exactly the failure mode the existing two-phase design prevents);
  let `carrying_capacity` silently block a migration the way it blocks
  a birth (Decision 1 is explicit about this asymmetry); invent a new
  individual-state encoding when `persistence::IndividualRecord`
  already exists and is already proven correct by the checkpoint
  system's own tests.

## Open Questions (resolved before Plan phase)

- Does a destination run `drive_destination` for *every* possible
  incoming transaction every tick, or only ones it already knows about
  via replicated state? → Every tick, for every transaction in
  `ManagementState.migrations` whose `destination_region` is this
  node's own region and whose state isn't yet `SourceFinalised` —
  mirrors how `drive_source`/`drive_destination` are already documented
  as "safe to call every tick, no-ops if nothing to do."
- Where does a region-node discover its neighbors' node/hostname
  mapping for the second channel? → Same `--peer=N=region-N:9001`-style
  flags already used for Raft, duplicated for the migration channel's
  own port (e.g. `--migration-peer=N=region-N:9002`) — reuses the
  project's existing hostname-resolution support, no new discovery
  mechanism.
