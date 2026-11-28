# Migration (`crates/migration`)

Cross-region boundary-crossing legality and the transaction lifecycle
that moves an individual's ownership from one region to another.
Describes the code as it exists today.

## What's actually implemented

### Boundary-crossing legality (`boundary.rs`)

- `RegionGridLayout { columns, total_regions }` describes the shared
  region grid (default: `columns = 3, total_regions = 6`, matching the
  fixed 6-region, 3-wide-by-2-tall world used throughout Phase A/B).
- `RegionGridLayout::neighbor(region, direction)` computes the adjacent
  region in the grid, using the same `column = index % columns; row =
  index / columns` indexing scheme as `geography::region_origin`. This
  is a **documented integration point, not a shared implementation**:
  `geography` doesn't expose a public neighbor lookup (and shouldn't
  have to depend on `motor`'s `Direction` type just to provide one), so
  this crate re-derives adjacency from the same layout rule instead.
  If `geography`'s internal `LAYOUT_COLUMNS`/region-count ever changes,
  `RegionGridLayout`'s defaults here must change to match — there's a
  cross-check test (`neighbor_computation_matches_geography_region_origin_adjacency`)
  that would catch a drift, but it only checks one pair, not every one.
- `attempt_boundary_crossing(...)` requires the individual to actually
  be standing at the edge tile the given direction would cross,
  requires a neighboring region to exist in the grid, and requires the
  wrapped-around tile on the other side to be passable (per
  `BoundaryConfig`). It never fetches or generates the destination
  region itself — the caller must already have that `RegionMap` on
  hand (in a real tick loop, from whichever process owns that region).

### Migration transaction lifecycle (`consensus::type_config`, not this crate)

The actual FSM — `ManagementCommand::{RequestMigration,
FreezeMigrationSource, PrepareMigrationDestination, CommitMigration,
ActivateMigrationDestination, FinalizeMigrationSource}` and
`ManagementState::migrations: BTreeMap<u64, MigrationTransaction>` —
lives in the `consensus` crate, not here, for the same reason tick
authorization and lifecycle transitions do: it's the single replicated
state machine every node must apply identically. This crate
(`protocol.rs`) only provides a thin async client surface over it,
mirroring `world_clock::tick`/`world_clock::lifecycle`'s relationship
to the rest of that same state machine.

Every step is strictly ordered (`Requested` → `SourceFrozen` →
`DestinationPrepared` → `Committed` → `DestinationActivated` →
`SourceFinalised`) and **idempotent from either direction**:
re-submitting a step that already happened (or that the transaction has
already moved past) is a safe no-op, not an error; skipping a step
ahead of where the transaction actually is gets rejected. Completed
transaction records are never removed, specifically so a very late
duplicate retry still resolves safely instead of hitting "transaction
not found."

### Payload transfer (`coordinator.rs`)

`MigrationCoordinator::drive_source`/`drive_destination` are the two
halves of the actual transfer, meant to be called once per tick by
whichever side they apply to (the source region's node calls
`drive_source`, the destination region's calls `drive_destination`):

- `drive_source` issues `RequestMigration`/`FreezeMigrationSource`
  (idempotent, safe to repeat), then sends the payload over a
  `transport::ReliableChannel` **exactly once** (it checks
  `has_pending_outbound` first so it doesn't reset the retry timer on
  every call — though if a duplicate low-level send ever did slip
  through anyway, A2.5's dedup cache absorbs it harmlessly). It only
  calls `FinalizeMigrationSource` once the **replicated state** shows
  `DestinationActivated` — never based on its own belief that the send
  succeeded.
- `drive_destination` only acts once `channel.try_receive()` actually
  yields the payload. Before that, there is nothing for it to do —
  it doesn't speculatively prepare/commit/activate.

This is the mechanism behind the core guarantee: **the individual's
actual payload transfer, not the small ownership decision, is the part
that can be interrupted** (per SPEC-infrastructure.md §9.3's boundary
between what Raft replicates and what the transport layer carries) —
and because every step reads back real state instead of assuming
success, an interrupted transfer simply stalls safely (stuck at
`SourceFrozen`, individual still solely owned by the source) rather
than losing or duplicating anything. See
`crates/migration/tests/interrupted_migration_fault_injection.rs` for
the actual fault-injection proof (a full network partition, not a
hypothetical).

## How to tweak this

- **Grid shape**: construct a custom `RegionGridLayout { columns,
  total_regions }` instead of `::default()` if the world's region
  layout ever changes — but see the integration-point caveat above;
  `geography`'s own layout must change to match.
- **Which terrain blocks a crossing**: construct a custom
  `BoundaryConfig { impassable_terrain }` — defaults match `motor`'s
  in-region defaults (deep ocean, mountain), but a boundary crossing
  could plausibly have different rules than in-region movement (e.g.
  permitting a river crossing but not ordinary river tiles elsewhere),
  which is exactly why this is a separate config from `MotorConfig`
  rather than reusing it directly.
- **Transport reliability parameters** (retry interval, max retries,
  queue sizes) for the payload channel are `transport::
  ReliableChannelConfig`, not owned by this crate — see
  `docs/mechanics/` for the transport layer itself (Phase A).
- There is currently no config for *how often* `drive_source`/
  `drive_destination` get called — that's the caller's tick loop, not
  something this crate schedules itself.
- **Trigger condition, as actually wired** (`tests/integration/tests/
  population.rs`, B5.2): a tick loop calls `attempt_boundary_crossing`
  when `motor::evaluate_action` rejects a `Move` with
  `ActionError::OutOfBounds` — i.e. the individual tried to step past
  its current region's edge. This crate doesn't define that trigger
  itself (it only judges legality once asked), so it's worth stating
  explicitly here rather than leaving it implicit in one test file.

## Interface-driven design: audited, no new trait introduced

Considered whether boundary-crossing legality or the transfer
coordinator should be a swappable trait (e.g. a `MigrationEligibility`
trait with multiple implementations coexisting). Declined for now, same
bar as the geography/ecology/biology audit from Phase B1/B2: there is
exactly one set of physical boundary rules and one transfer mechanism
in the running world at a time — nothing currently needs two migration
eligibility policies active simultaneously. If a future experiment
needs that (e.g. comparing strict vs. permissive crossing rules as a
scientific variable), `attempt_boundary_crossing`'s `BoundaryConfig`
parameter already provides that axis of variation without a trait;
a trait would only earn its complexity if the *algorithm*, not just its
parameters, needed to vary.
