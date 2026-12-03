# Task List: Wiring Real Cross-Region Migration

Spec: `SPEC-colonization-and-migration.md`. Index in
`tasks/plan-colonization-and-migration.md`.

---

## M1 — Neighbor Terrain, No New Dependency

#### Task M1.1: Local neighbor-terrain regeneration
**Description:** A region-node can regenerate any neighbor's
`simulation_core::RegionRuntime` (terrain only — not a live population)
locally from `(world_seed, neighbor_region_id)`, the same pure,
deterministic generation every region already uses for its own
terrain. No network call, no new dependency.
**Acceptance criteria:**
- [x] A real region-node, given only its own config, can produce the
      exact same terrain for region N that region N's own process
      produces for itself
**Verification:** `cargo test -p region-node`
**Dependencies:** None
**Estimated scope:** S

### Checkpoint M1
- [x] Review with human before proceeding to M2

---

## M2 — A Dedicated Migration Transport Channel

#### Task M2.1: Second UDP `ReliableChannel`, new CLI flags
**Description:** `--migration-bind=<addr>` and
`--migration-peer=N=host:port` (mirrors `--bind`/`--peer`'s existing
shape exactly). A second `UdpTransport`/`ReliableChannel` instance,
independent of the Raft one — do NOT touch `consensus::network::
NetworkShared` or its existing `pump_once` drop-on-parse-failure
behavior (confirmed: that function already silently drops any bytes
that don't parse as its own `RpcMessage`, so migration traffic cannot
safely share that channel without modifying Raft's own network code,
which is explicitly out of scope — see spec Decision 2).
**Acceptance criteria:**
- [x] A real region-node process binds and uses a second, independent
      channel for migration traffic, proven not to interfere with the
      existing Raft channel's own tests
**Verification:** `cargo test -p region-node`, `cargo build -p region-node`
**Dependencies:** None
**Estimated scope:** M

### Checkpoint M2
- [x] Review with human before proceeding to M3

---

## M3 — Detecting a Real Crossing Attempt

#### Task M3.1: `resolve_movement` triggers a real migration instead of silently blocking
**Description:** When a `Move` would cross into a neighbor the node now
has terrain for (M1) and `migration::attempt_boundary_crossing` says
it's legal, instead of being silently blocked (today's behavior,
unchanged for a neighbor the node still doesn't recognize at all —
e.g. true world edges), initiate a real migration transaction.
**Acceptance criteria:**
- [x] A real individual at a real region edge, walking toward a real
      neighbor, triggers a real `ManagementCommand::RequestMigration`
      — proven against real `RegionPopulation`/`advance_one_tick`
**Verification:** `cargo test -p simulation-core -p region-node`
**Dependencies:** M1.1, M2.1
**Estimated scope:** M

### Checkpoint M3
- [x] Success Criterion 1 demonstrated
- [x] Review with human before proceeding to M4

---

## M4 — Driving the Transaction End-to-End

#### Task M4.1: Payload encode/decode via the existing `IndividualRecord`
**Description:** Reuse the existing `SimIndividual` ↔
`persistence::IndividualRecord` conversion (already used for
checkpointing) + `postcard` for the migration payload. Do not invent a
second encoding.
**Acceptance criteria:**
- [x] A real `SimIndividual`'s full state (biology, brain snapshot,
      memory, held object, genealogy) round-trips through encode/decode
      unchanged
**Verification:** `cargo test -p region-node -p persistence`
**Dependencies:** None (can run in parallel with M1-M3)
**Estimated scope:** S

#### Task M4.2: Real two-node transaction proof using `transport::SimulatedTransport`
**Description:** **Do this before attempting any live-cluster
verification.** `crates/transport/src/simulated.rs`'s
`SimulatedTransport`/`SimulatedNetwork` (already used by
`consensus::network`'s own tests for deterministic multi-node Raft
testing) lets you prove the *entire* migration transaction — both
`MigrationCoordinator::drive_source` and `drive_destination`, real
replicated `ManagementState`, real payload transfer — in a fast,
deterministic, in-memory test with two simulated nodes. This is your
primary verification tool for this phase, not the live podman cluster.
**Acceptance criteria:**
- [x] A real individual's full state transfers from a simulated source
      node's live population to a simulated destination node's live
      population, through the real transaction FSM, with no payload
      ever bypassing replicated consensus state
**Verification:** `cargo test -p region-node -p migration -p consensus`
**Dependencies:** M3.1, M4.1
**Estimated scope:** L — this is the hardest task in this spec; budget
real time for it

**Status:** the lower-level FSM proof was already satisfied by pre-
existing, already-committed tests in `crates/migration/tests/
interrupted_migration_fault_injection.rs` (from the earlier B4.3/B4
phase, predating this spec) —
`a_migration_with_no_faults_completes_and_delivers_the_payload_intact`
proves exactly this against a real two-"node" `SimulatedTransport`/
replicated-Raft harness, including full brain-Q-value fidelity.
Confirmed still passing.

Additionally, this task added a real end-to-end proof of the actual
*production* integration (`region-node`'s own `drive_migrations`):
`region-node::tests::drive_migrations_moves_a_real_individual_between_two_real_nodes_end_to_end`
runs two real `Raft` members over real loopback UDP (not simulated),
with each side's own migration channel + migration-report side-
channel, and shows a real individual moving from one real
`RegionPopulation` to another. Building this test caught a genuine
race-condition bug (now fixed): the leader's autonomous
`FinalizeMigrationSource` step could commit before the destination
had actually drained its own channel, and the original `incoming`
filter excluded already-`SourceFinalised` transactions — permanently
stranding the payload. Fixed by not filtering on `SourceFinalised` in
`drive_migrations`'s incoming scan (see that function's own updated
doc comment).

#### Task M4.3: Restart-safety proof
**Description:** A migration transaction in flight survives a
source *or* destination node restart mid-transaction without
duplicating or losing the individual — reusing
`MigrationCoordinator`'s existing idempotent-step design and this
project's existing incarnation/restart handling (see
`next_durable_incarnation` in `region-node/src/main.rs`).
**Acceptance criteria:**
- [x] Success Criterion 4, proven against a real simulated restart
      mid-transaction, not asserted by inspection
**Verification:** `cargo test -p region-node -p migration`
**Dependencies:** M4.2
**Estimated scope:** M

New test file: `crates/migration/tests/node_restart_mid_transaction.rs`
— proves both a destination-restart and a source-restart mid-
transaction (fresh `ReliableChannel`/`IncarnationId`, same durable
`GenesisStorage`/replicated state), exactly once delivered, never
duplicated.

### Checkpoint M4
- [x] Success Criteria 2, 4 demonstrated
- [x] Review with human before proceeding to M5

---

## M5 — No Capacity Gate on Arrival

#### Task M5.1: Destination admits a migrant regardless of `carrying_capacity`
**Description:** Per spec Decision 1 — migration arrivals are NOT
gated by `carrying_capacity` (unlike births). Document this asymmetry
directly in the admission code path, not just the spec.
**Acceptance criteria:**
- [x] Success Criterion 3: a destination already at/above
      `carrying_capacity` still accepts a real migrant, proven against
      real `RegionPopulation` state
**Verification:** `cargo test -p region-node`
**Dependencies:** M4.2
**Estimated scope:** S

### Checkpoint M5
- [x] Success Criterion 3 demonstrated
- [x] Review with human before proceeding to M6

---

## M6 — Chronicle Event and Final Review

#### Task M6.1: `chronicle::Event::IndividualMigrated` (or similar)
**Description:** Real, read-only record of a completed migration —
same invariant every other chronicle event already keeps (chronicle
never reads `migration`/`consensus` state, only records the fact a
caller already resolved).
**Acceptance criteria:**
- [x] A real completed migration produces a real event in the
      destination's event log
**Verification:** `cargo test -p chronicle -p region-node`
**Dependencies:** M4.2
**Estimated scope:** S

#### Task M6.2: Architectural review
**Description:** Confirm: no change to `RegionGridLayout`'s adjacency
math, no change to `attempt_boundary_crossing`'s legality rules, no
multi-hop routing, migration never bypasses Raft's replicated decision
state, `NetworkShared`'s existing Raft network code genuinely
untouched.
**Acceptance criteria:**
- [x] Every claim verified by direct inspection
**Verification:** Code review documented
**Dependencies:** M1-M5 complete
**Estimated scope:** S

Direct inspection confirmed via `git diff --stat -- crates/migration/src/
crates/consensus/src/network.rs crates/consensus/src/type_config.rs`
showing zero changes to any of those files. No multi-hop routing was
added (`drive_migrations` only ever handles one direct-neighbor hop per
transaction, matching `attempt_boundary_crossing`'s own single-hop
design). Migration commands are only ever submitted via
`migration::issue_migration_command`/`raft.client_write` — never a
"copy the bytes and hope" shortcut.

One deliberate, documented deviation from literally calling
`migration::MigrationCoordinator::drive_source`/`drive_destination` in
`region-node`'s own production code: empirically confirmed during this
task (see `drive_migrations`'s own doc comment) that a non-leader
node's `raft.client_write` always fails with `ForwardToLeader`, so a
single process generally cannot both submit replicated commands *and*
own the source/destination's physical channel identity. `region-node`
re-sequences the identical `ManagementCommand` steps across whichever
node actually holds the leader role (via a new best-effort side-
channel, `MigrationReport`) vs. whichever node actually holds the
channel evidence — same commands, same FSM, just not invoked through
the coordinator's two convenience methods in that one binary.
`crates/migration/tests/` still exercises `drive_source`/
`drive_destination` directly and proves them correct.

### Checkpoint M6 — Spec Complete
- [x] All 6 Success Criteria from `SPEC-colonization-and-migration.md`
      tallied honestly
- [x] `make build && make test && make lint` clean (`cargo fmt --all
      -- --check` has ~157 **pre-existing** diffs unrelated to this
      spec — confirmed via `git stash` against the exact pre-task
      commit; `cargo clippy --all-targets -- -D warnings` is clean on
      every crate this spec touched)
- [x] Human sign-off — including an honest note on whether live
      multi-container (podman) verification was actually performed, or
      only the in-memory `SimulatedTransport` proof (M4.2) was — both
      are valuable, but they are not the same bar, and the final report
      must say which was achieved

Only the in-memory `SimulatedTransport`/real-Raft proof was performed
(M4.2's pre-existing tests + this task's new
`node_restart_mid_transaction.rs`). Live multi-container (podman)
verification was **not** attempted — see the final report for why.
