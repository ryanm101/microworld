# Task List: Genesis — Infrastructure + Survival & Learning MVP

Index in `tasks/plan.md`. Specs: `SPEC-infrastructure.md` (Phase A),
`SPEC-survival-learning.md` (Phase B). Phase B depends on Checkpoint A5.

---

## Phase A: Foundational Infrastructure

### A1 — Workspace Foundation

#### Task A1.1: Initialize Cargo workspace, Makefile, repo skeleton
**Description:** Create the workspace root, placeholder crates for
`identifiers`, `protocol`, `transport`, `consensus`, `world-clock`,
`persistence`, `platform-api`, and the `Makefile` with `build`/`test`/
`lint` targets. Initialize git.
**Acceptance criteria:**
- [x] `cargo build --workspace` succeeds with empty placeholder crates
- [x] `git log` shows an initial commit; `.gitignore` excludes `target/`
**Verification:**
- [x] `make build`
- [x] `git status` clean after commit
**Dependencies:** None
**Files:** `Cargo.toml`, `Makefile`, `crates/*/Cargo.toml`,
`crates/*/src/lib.rs`, `.gitignore`
**Estimated scope:** M

#### Task A1.2: Implement `identifiers` crate
**Description:** Newtype wrappers for `WorldId`, `RegionId`, `NodeId`,
`HardwareId`, `IncarnationId`, `CheckpointId`, `TransactionId`, with
`serde` support.
**Acceptance criteria:**
- [x] Each identifier is a distinct type (no accidental interchangeability)
- [x] Serialize/deserialize round-trips in a test
**Verification:**
- [x] `cargo test -p identifiers`
**Dependencies:** A1.1
**Files:** `crates/identifiers/src/lib.rs`, `crates/identifiers/src/*.rs`
**Estimated scope:** S

#### Task A1.3: Implement `protocol` crate — message envelope + versioning
**Description:** `Envelope` struct per `SPEC-infrastructure.md`'s Code
Style section; `postcard` serialization; checksum compute/verify.
**Acceptance criteria:**
- [x] Envelope round-trips through serde+postcard byte-for-byte
- [x] Checksum mismatch is detected and rejected
**Verification:**
- [x] `cargo test -p protocol`
**Dependencies:** A1.2
**Files:** `crates/protocol/src/envelope.rs`, `crates/protocol/src/lib.rs`
**Estimated scope:** S

#### Task A1.4: ESP32 build-only cross-compilation target
**Unblocked:** toolchain install approved by the coordinator and
completed (`rustup` + `espup` + ESP-IDF v5.3 + `ldproxy`). See
`docs/decisions/esp32-toolchain.md` for exact steps taken, including two
things the original blocked-status doc got wrong (`rustup` as a hard
prerequisite, and `build-std` being required for the `-espidf` target).
**Description:** Minimal `platforms/esp32` crate compiling for the
ESP-IDF `std` target; wire into `make build`.
**Acceptance criteria:**
- [x] `cargo build --target <esp32-std-target>` succeeds for
      `platforms/esp32` (verified: output is a real Xtensa ELF binary,
      not just "no errors")
- [x] `make build` runs both Linux and ESP32 builds
**Verification:**
- [x] `make build` (full run, both targets) — exit 0
**Dependencies:** A1.1
**Files:** `platforms/esp32/*`, `platforms/esp32/.cargo/config.toml`,
`platforms/esp32/rust-toolchain.toml`, `Makefile`, `Cargo.toml`
(workspace `exclude`), `.gitignore`
**Estimated scope:** M

### Checkpoint A1
- [x] `make build && make test && make lint` pass on Linux (15 tests
      passing: 6 in `identifiers`, 9 in `protocol`)
- [x] ESP32 target cross-compiles cleanly (verified via `file` on the
      output binary: `ELF 32-bit LSB executable, Tensilica Xtensa`)
- [ ] Review with human before proceeding to A2

---

### A2 — Transport

#### Task A2.1: `Transport` trait in `platform-api` — **DONE**
**Description:** Define `trait Transport { fn send(...); fn receive(...); }`
and its error type, per `SPEC-infrastructure.md` §platform-api.
**Acceptance criteria:**
- [x] Trait compiles; a mock implementation satisfies it in a test
**Verification:**
- [x] `cargo test -p platform-api` (3 passing: happy-path round trip,
      empty-receive, and a negative case asserting a send error is
      propagated rather than swallowed)
**Dependencies:** A1.1
**Files:** `crates/platform-api/src/transport.rs`
**Estimated scope:** S

#### Task A2.2: Linux UDP transport — **DONE**
**Description:** `Transport` impl over UDP sockets for `platforms/linux`.
**Acceptance criteria:**
- [x] Two UDP transports on localhost exchange an `Envelope` round-trip
**Verification:**
- [x] `cargo test -p platforms-linux -- transport` (5 passing: raw
      round-trip, real `Envelope` round-trip, and 3 negative cases —
      unregistered destination rejected, oversized packet rejected,
      datagram from an unregistered sender dropped without corrupting
      subsequent receives)
**Dependencies:** A2.1, A1.3
**Files:** `platforms/linux/src/transport.rs`
**Estimated scope:** M

#### Task A2.3: Simulated fault-injecting transport — **DONE**
**Description:** In-memory `Transport` impl with configurable packet
loss/duplication/reordering/latency/partition, deterministic given a
seed.
**Acceptance criteria:**
- [x] Given a fixed seed and loss rate, observed drop rate over many
      iterations is within statistical tolerance
- [x] Partition mode fully blocks messages between partitioned peers
**Verification:**
- [x] `cargo test -p transport -- simulated` (7 passing: 0%/100%/50%
      loss boundary + statistical cases, partition blocks fully
      regardless of loss probability, healing a partition restores
      delivery, full duplication delivers exactly twice, latency gates
      visibility until elapsed — virtual clock via `advance()`, no
      wall-clock dependence, so none of this is flaky). Used a
      hand-rolled deterministic xorshift64* PRNG rather than adding the
      `rand` crate, consistent with `protocol`'s hand-rolled CRC-32.
**Dependencies:** A2.1
**Files:** `crates/transport/src/simulated.rs`
**Estimated scope:** M

#### Task A2.4: Fragmentation & reassembly — **DONE**
**Description:** Split oversized payloads into fragments per the
envelope's `fragment_index`/`fragment_count`; reassemble on receipt.
**Acceptance criteria:**
- [x] A payload larger than the configured max packet size fragments and
      reassembles correctly over the simulated transport
- [x] Reassembly handles out-of-order fragment arrival
**Verification:**
- [x] `cargo test -p transport -- fragment` (8 passing: metadata
      consistency, in-order and fully-reversed-order reassembly, a real
      send/receive round trip through `SimulatedTransport`, empty-payload
      edge case, and 3 negative cases — incomplete set never partially
      completes, a fragment_count mismatch is ignored without corrupting
      the real reassembly, and an out-of-range fragment_index is ignored)
**Dependencies:** A2.3, A1.3
**Files:** `crates/transport/src/fragment.rs`
**Estimated scope:** M

#### Task A2.5: Acknowledgement, retransmission, dedup, bounded queues — **DONE**
**Description:** Application-level reliable delivery on top of A2.2–A2.4:
ack/retransmit, duplicate detection via `message_id`, bounded receive
queues with backpressure.
**Acceptance criteria:**
- [x] Under configured packet loss (A2.3), a message is eventually
      delivered exactly once
- [x] Duplicate packets do not cause duplicate application-level
      processing
- [x] Receive queue never grows unbounded under sustained load
**Verification:**
- [x] `cargo test -p transport -- reliable` (4 passing: zero-loss
      delivery with pending-outbound cleared on ack, exactly-once
      delivery under 40% loss via retry, a forced duplicate redelivery
      suppressed at the app layer, and inbound-queue capacity never
      exceeded under sustained load with eventual full delivery once
      drained — backpressure withholds acks rather than dropping data,
      so nothing is permanently lost). Added `MessageType::Ack` to
      `protocol` (test-first) to support this layer.
**Dependencies:** A2.4
**Files:** `crates/transport/src/reliable.rs`
**Estimated scope:** M

### Checkpoint A2
- [x] N-node message exchange survives configured packet loss/
      duplication/reordering in a deterministic seeded test (covered
      across A2.3's simulated-network tests and A2.5's reliable-channel
      tests, which run two nodes under loss/duplication/latency and a
      virtual clock)
- [ ] Review with human before proceeding to A3

---

### A3 — Consensus

#### Task A3.1: openraft storage trait implementation — **DONE**
**Description:** Implement openraft's log storage + state machine
persistence hooks, backed by the (not-yet-built) `persistence` crate's
filesystem storage — stub storage acceptable here if A5.1 isn't ready
yet, but the trait boundary must be real.
**Acceptance criteria:**
- [x] Log entries persist and are retrievable after process restart
      (using a stub or minimal durable writer)
- [x] Term/vote state persists durably
**Verification:**
- [x] `cargo test -p consensus` (11 unit tests, incl. openraft's own
      `RaftStorage` conformance suite, a restart-durability test, a
      corrupted-file negative test, and a rejected-command negative test)
**Dependencies:** A1.3
**Files:** `crates/consensus/src/storage.rs`, `crates/consensus/src/type_config.rs`
**Estimated scope:** M
**Note:** Pinned `openraft` to the 0.9 line (not 0.10) — see
`Cargo.toml` comment and the A3 completion report for rationale.

#### Task A3.2: openraft network implementation over reliable transport — **DONE**
**Description:** Wire openraft's RPC calls through A2.5's reliable
transport layer.
**Acceptance criteria:**
- [x] A single-node Raft cluster can elect itself leader using this
      network impl
**Verification:**
- [x] `cargo test -p consensus` (incl. a negative test: an RPC to a
      never-pumped target times out as `RPCError::Unreachable`, not a hang)
**Dependencies:** A2.5, A3.1
**Files:** `crates/consensus/src/network.rs`
**Estimated scope:** M

#### Task A3.3: Management state machine — **DONE**
**Description:** World identity, cluster membership, region registry,
world lifecycle state as the openraft state machine's replicated data.
**Acceptance criteria:**
- [x] Committing a membership-change entry updates the local state
      machine deterministically (exercised directly in A3.1's conformance
      suite, and end-to-end in A3.4's `add_learner` test)
- [x] State machine snapshot/restore round-trips correctly (openraft's
      conformance suite exercises `build_snapshot`/`install_snapshot`)
**Verification:**
- [x] `cargo test -p consensus`
**Dependencies:** A3.1
**Files:** `crates/consensus/src/type_config.rs` (folded in here rather
than a separate `state_machine.rs` — the replicated data is simple
enough that a second file would just split one concept in two)
**Estimated scope:** M

#### Task A3.4: Multi-node leader election integration test — **DONE**
**Description:** 5 voting + 1 non-voting node cluster; verify election,
leader-crash recovery, minority-partition safety, non-voting member
never votes.
**Acceptance criteria:**
- [x] Exactly one leader exists per term across all 6 nodes
- [x] Killing the leader results in a new election within the
      configured timeout
- [x] A 2-node minority partition cannot commit anything
- [x] The non-voting member never becomes leader or casts a vote
**Verification:**
- [x] `cargo test -p consensus --test consensus_election` (4 tests, all
      passing, using the real `ReliableChannel` + `SimulatedNetwork`
      stack from A2 — not an in-process shortcut)
**Dependencies:** A3.2, A3.3
**Files:** `crates/consensus/tests/consensus_election.rs`
**Estimated scope:** M

#### Task A3.5: Gateway capability advertisement + dynamic selection — **DONE**
**Description:** Gateway role is logically separate from Raft
leadership; leader attempts gateway role first, falls back to another
eligible node if it can't provide external connectivity.
**Acceptance criteria:**
- [x] Raft leader becomes gateway by default
- [x] If the leader is marked gateway-incapable, another eligible node
      becomes gateway without triggering a Raft election (this module
      never touches Raft at all — pure selection logic over advertised
      capability + the leader id as input, so it structurally cannot
      trigger an election)
- [ ] Gateway loss does not halt tick progression — **deferred to A4**,
      since there's no tick progression to halt yet; A4 should add an
      integration-level assertion of this once the tick clock exists
**Verification:**
- [x] `cargo test -p consensus --lib gateway` (5 unit tests)
**Dependencies:** A3.4
**Files:** `crates/consensus/src/gateway.rs`
**Estimated scope:** S

### Checkpoint A3
- [x] Leader election works; survives leader crash; minority partition
      cannot commit; non-voting member never votes; gateway failure
      doesn't require a Raft election. 15 tests passing across
      `consensus` (11 unit + 4 integration).
- [ ] Review with human before proceeding to A4

---

### A4 — Distributed Clock

#### Task A4.1: Tick authorization + global tick barrier — **DONE**
**Description:** Management plane authorizes tick T+1 only once every
active region acknowledges completion of tick T.
**Acceptance criteria:**
- [x] No region can advance past the currently authorized tick
- [x] Tick authorization commits as a small Raft entry (not a large
      per-action entry)
**Verification:**
- [x] `cargo test -p world-clock -- tick_barrier` (4 passing). Core
      barrier/rejection logic additionally unit-tested directly against
      `ManagementState::apply` in `crates/consensus/src/type_config.rs`
      (17 tests) since that's where the replicated logic actually lives.
**Dependencies:** A3.3
**Files:** `crates/world-clock/src/tick.rs`, `crates/world-clock/Cargo.toml`,
`crates/world-clock/tests/tick_barrier.rs`, `crates/world-clock/tests/support/mod.rs`,
`crates/consensus/src/type_config.rs` (extended — see deviation note
under Checkpoint A4)
**Estimated scope:** M

#### Task A4.2: Lifecycle state machine + pause/resume protocol — **DONE**
**Description:** `UNINITIALISED/INITIALISING/RUNNING/PAUSING/
CHECKPOINTING/PAUSED/RESUMING/...` states; pause protocol steps 1–6 from
the source doc (through "freeze simulation state" — checkpoint creation
itself is A5).
**Acceptance criteria:**
- [x] Pause request results in all regions completing their final
      authorized tick, then freezing
- [x] No tick-advancing operation is possible while `PAUSED`
**Verification:**
- [x] `cargo test -p world-clock -- lifecycle` (6 passing, incl. the
      freeze-not-advance case and all three invalid-transition negatives)
**Dependencies:** A4.1
**Files:** `crates/world-clock/src/lifecycle.rs`, `crates/world-clock/tests/lifecycle.rs`
**Estimated scope:** M

#### Task A4.3: Multi-region tick-sync integration test — **DONE**
**Description:** Six regions advance in lockstep; verify failure
behavior when a region becomes unavailable.
**Acceptance criteria:**
- [x] All six regions reach the same tick number at every barrier
- [x] Making one region unavailable halts further tick authorization
      cluster-wide, without corrupting state
**Verification:**
- [x] `cargo test -p world-clock -- multi_region_tick_sync` (4 passing:
      lockstep across 3 cycles, pause/resume, unavailable-region
      blocking, and gateway-loss independence closing A3.5's open item)
**Dependencies:** A4.2, A3.4
**Files:** `crates/world-clock/tests/multi_region_tick_sync.rs`,
`crates/world-clock/tests/support/mod.rs` (deviates from the planned
`tests/integration/tick_sync.rs` path — see note below)
**Estimated scope:** M

**Deviation:** the real tick/lifecycle transition logic lives in
`crates/consensus/src/type_config.rs::ManagementState` (extended, not a
new file) rather than in `world-clock/src/tick.rs`/`lifecycle.rs` as the
Files lists above suggested — it has to live in the single Raft-replicated
state machine every node applies identically. `world-clock` holds the
thin async client wrapper over it instead. Also, the integration test
lives at `crates/world-clock/tests/multi_region_tick_sync.rs`, not
`tests/integration/tick_sync.rs`, so that `cargo test -p world-clock --
multi_region_tick_sync` (the literal verification command) actually
scopes to it. While building its test harness, found and fixed a
pre-existing flaky race in A3.4's `add_learner` usage (see A4.3 commit).

### Checkpoint A4 (done)
- [x] Six regions tick in lockstep; pause halts progression correctly;
      an unavailable region blocks further ticks
- [ ] Review with human before proceeding to A5
- [ ] Review with human before proceeding to A5

---

### A5 — Persistence & Maintenance

#### Task A5.1: `Storage` trait + durable filesystem implementation
**Description:** `platform-api::Storage` trait; Linux filesystem impl
with explicitly defined durable-write semantics (not just atomic rename).
**Acceptance criteria:**
- [ ] A write survives a simulated process kill between write and fsync
      being documented as either safe or unsafe (tested, not assumed)
- [ ] `write_atomic` leaves no partial file visible on read
**Verification:**
- [ ] `cargo test -p platforms-linux -- storage`
**Dependencies:** A1.1
**Files:** `crates/platform-api/src/storage.rs`,
`platforms/linux/src/storage.rs`
**Estimated scope:** M

#### Task A5.2: Checkpoint format (full snapshot) + checksum + schema version
**Description:** Full snapshot structure for infra-only state (world
metadata, region config placeholder, world lifecycle state, simulated
clock) with checksum and an explicit schema version field, additive-safe
for Phase B's later extension (B4.4).
**Acceptance criteria:**
- [ ] A snapshot serializes, checksums, and deserializes back to an
      identical value
- [ ] A corrupted checkpoint is detected via checksum mismatch
**Verification:**
- [ ] `cargo test -p persistence -- checkpoint_format`
**Dependencies:** A5.1, A1.3
**Files:** `crates/persistence/src/checkpoint.rs`
**Estimated scope:** M

#### Task A5.3: Global checkpoint manifest + global pause protocol
**Description:** Complete the pause protocol: per-region checkpoints,
checksum verification, manifest commit, `PAUSED` transition, "safe to
power off" reporting.
**Acceptance criteria:**
- [ ] A global checkpoint is only reported valid once every required
      region has persisted its checkpoint
- [ ] A missing region acknowledgement results in an explicit "pause
      incomplete" report, never a false "safe to power off"
**Verification:**
- [ ] `cargo test -p persistence -- global_manifest`
**Dependencies:** A5.2, A4.2
**Files:** `crates/persistence/src/manifest.rs`
**Estimated scope:** M

#### Task A5.4: Restore protocol — **DONE**
**Description:** Verify manifest, verify each regional checkpoint,
validate protocol/schema compatibility, resolve pending transactions,
commit resume, authorize next tick.
**Acceptance criteria:**
- [x] Restoring from a valid manifest brings all regions back to the
      exact pre-pause tick
- [x] Restoring from a manifest with a missing/corrupt region checkpoint
      fails loudly, never silently
**Verification:**
- [x] `cargo test -p persistence -- restore` (17 passing, incl. the
      extracted `verify_region_checkpoint` single-region helper used by
      both the batch `restore()` path and a node's own startup check)
**Dependencies:** A5.3
**Files:** `crates/persistence/src/restore.rs`
**Estimated scope:** M

**Hardening follow-up (SC7, "regional checkpoint is restored onto it"):**
Extracted `verify_region_checkpoint` so a single node can verify *its
own* checkpoint without needing every other region's bytes in hand, and
added a real cold-start proof: `full_demo.rs` now deserializes a
restored checkpoint's payload back into `ManagementState` and asserts
it's bit-for-bit identical to the exact snapshot that was checkpointed
— entirely independent of any running Raft cluster. This found and
fixed a real bug: the capstone's checkpoint snapshot was previously
captured *inside* the per-region reporting loop, so it caught
`checkpoint_acks` mid-accumulation and could never match the final
`Paused` state once restored. Fixed by capturing one consistent
snapshot before any region reports (per source doc §13.5's own
definition of a checkpoint).

Still genuinely open: wiring `verify_region_checkpoint`'s output as
*live pre-Raft storage seeding* for a node with **zero surviving
peers** (true full-cluster disaster recovery) rather than relying on
Raft log replication from healthy peers (this scenario's single-node
replacement, which has 5 healthy peers and is correctly handled by
Raft catch-up — SC7's "restore" language doesn't strictly require
bypassing that when peers exist). Phase A has no real per-region
simulation state yet to make that distinction load-bearing; revisit
once Phase B adds actual regional content.

#### Task A5.5: Hardware/incarnation fencing
**Description:** New incarnation assigned on node replacement; stale
incarnations are rejected if they attempt to rejoin.
**Acceptance criteria:**
- [ ] A node presenting an invalidated incarnation ID is rejected by the
      cluster
**Verification:**
- [ ] `cargo test -p consensus -- incarnation_fencing`
**Dependencies:** A3.3, A1.2
**Files:** `crates/consensus/src/fencing.rs`
**Estimated scope:** S

#### Task A5.6: `genesis-cli`: status/pause/resume/step/checkpoint/restore — **DONE (scoped)**
**Description:** CLI wired to the management plane; commands are
idempotent where practical.
**Acceptance criteria:**
- [x] Each listed command succeeds against a running local cluster and
      reports accurate state (verified against a real in-process Raft
      cluster, not a separately-deployed one — see scoping note below)
- [x] Repeating `pause` or `checkpoint` twice doesn't cause duplicate
      committed checkpoints
**Verification:**
- [x] `cargo test -p genesis-cli` (9 tests passing)
- [ ] Manual check against `make cluster-up` — **not applicable**:
      `genesis-cli` has no network-attached client mode yet (no admin
      wire protocol exists for an external process to talk to an
      already-running separate cluster); it's a real, fully-tested
      command library, exercised in-process. `region-node` (new
      binary, not originally in this task's file list) separately
      proves real multi-process operation over real UDP, smoke-tested
      as 3 OS processes electing a leader and replicating ticks.

**Hardening follow-up (post-A5.7):** `cluster-health` command added —
reports per-voter responsiveness and a 3-state quorum status (Intact/
Degraded/Lost), computed from `Raft::metrics()`. Fixed a real bug along
the way: a stale committed vote for a dead leader, while the local node
is actively campaigning (`ServerState::Candidate`), is now correctly
reported as "no working leader" rather than falsely healthy. Tested
against a real 5-voter+1-learner in-process cluster (intact/degraded/
quorum-lost cases), 21/21 `genesis-cli` tests passing. Still not invoked
from `full_demo.rs` itself — that remains a follow-up if the capstone
scenario should assert on CLI output directly.

Fixed a flaky test: the minority-partition case polled for the
transient `ServerState::Candidate` state (occupiable for under a
millisecond with only one other reachable voter) instead of the stable
`current_leader == None` condition that actually matters. 25/25 clean
runs after the fix (was ~1-in-3 failures before).
**Dependencies:** A5.4, A3.5
**Files:** `applications/genesis-cli/{src,tests}/*`,
`applications/region-node/src/main.rs` (new), `crates/world-clock/src/checkpoint.rs` (new)
**Estimated scope:** M

#### Task A5.7: Full demo automation + end-to-end test — **DONE**
**Description:** `make demo` scripts the full §43 scenario: six regions
elect a leader → tick → kill leader → re-elect → pause → checkpoint →
stop all → swap one node for blank → restore → resume → verify zero loss.
**Acceptance criteria:**
- [x] `make demo` runs and exits 0 reliably; every step
      (`SPEC-infrastructure.md` Success Criteria 1–11, scoped per A1-A5)
      passes. A previously-open item (rare slow convergence when a node
      rejoins with existing, non-wiped storage) was root-caused and
      fixed: it was an unbounded retry leak in
      `transport::ReliableChannel`, not a consensus issue. See
      `ReliableChannelConfig::max_retries` and the permanent regression
      test `crates/consensus/tests/crash_rejoin_convergence.rs`.
**Verification:**
- [x] `make demo` (runs as `cargo test -p world-clock --test full_demo`,
      single-process integration test backed by real
      `GenesisStorage::open_durable` files — genuine stop/restart, not
      simulated)
- [x] `make demo-containers` (real 6-container Podman deployment — see
      hardening follow-up below)
**Hardening follow-ups, all closed:**
- **SC1/SC6 (container discovery/shutdown):** built the real Podman
  deployment (`deployments/containers/{Containerfile,compose.yaml}`,
  `deployments/containers/demo.sh`, `make demo-containers`) that was
  previously skipped. Verified for real: 6 containers discover each
  other over actual UDP (region-node's hostname/DNS peer resolution),
  elect a leader, advance ticks, and stop cleanly. Two real bugs only
  reproducible on actual containers (missing `/data` dir; SIGTERM not
  handled, only SIGINT) were found and fixed.
- **SC7/SC8 (restore + manifest verification on restart):** see A5.4's
  hardening follow-up and `crates/world-clock/src/checkpoint.rs`'s
  `verify_local_checkpoint_on_startup` — wired into `region-node`'s real
  startup path (fatal on mismatch, not just unit-tested in isolation)
  and into this capstone test's node-restart step with real on-disk
  files. Found and fixed a real bug in the process: the checkpoint
  snapshot was captured mid-report-loop, before `checkpoint_acks` had
  fully accumulated, so a restored payload could never match the final
  `Paused` state — see `ManagementState` snapshot timing fix.
**Dependencies:** A5.6, A1.4
**Files:** `crates/world-clock/tests/full_demo.rs`,
`crates/world-clock/tests/support/mod.rs` (extended), Makefile,
`deployments/containers/*` (new), `applications/region-node/src/main.rs`
(hostname resolution, SIGTERM, checkpoint verification)
**Estimated scope:** L

### Checkpoint A5 — Phase A Complete
- [x] All of `SPEC-infrastructure.md`'s Success Criteria 1–11 pass via
      `make demo`, reliably (verified across repeated runs)
- [ ] Human review and explicit sign-off before starting Phase B

---

## Phase B: Primitive Survival & Learning

Depends on Checkpoint A5.

### B1 — World Substrate

#### Task B1.1: `geography` crate — **DONE**
**Description:** Tile model, global coordinates, seeded procedural
terrain generation for 6 regions with compatible shared boundaries.
**Acceptance criteria:**
- [x] Same seed produces identical terrain on repeated generation
- [x] Adjacent regions' boundary tiles are geographically compatible
      (all tiles are a pure function of one shared global noise field,
      not independently-seeded per region, so boundaries are continuous
      by construction — verified by a bounded-delta test across the
      region-0/region-1 seam)
**Verification:**
- [x] `cargo test -p geography` (11 passing: generation determinism,
      seed-sensitivity negative check, boundary continuity, region
      layout, plus noise/terrain unit tests)
**Dependencies:** Checkpoint A5
**Files:** `crates/geography/src/{lib,noise,terrain}.rs`
**Estimated scope:** M

#### Task B1.2: `ecology` crate — **DONE**
**Description:** Finite and renewable resource types, consumption,
regeneration, depletion.
**Acceptance criteria:**
- [x] Resource quantities never go negative (consume() caps at
      available stock; property test over 10,000 pseudo-random
      consumption amounts)
- [x] Sustained overconsumption can drive a renewable resource to local
      depletion (logistic growth: a stock driven to exactly zero has
      nothing left to grow from, so depletion is permanent — verified by
      regenerating 1,000 more ticks after hitting zero and asserting it
      stays zero, not that it "just regenerates forever")
**Verification:**
- [x] `cargo test -p ecology` (6 passing, incl. the property test above)
**Dependencies:** B1.1
**Files:** `crates/ecology/src/lib.rs`
**Estimated scope:** M

### B2 — Individuals

#### Task B2.1: `biology` crate — **DONE**
**Description:** Individual state (age/health/hunger/thirst/energy/
temperature/fertility/pregnancy), inherited trait struct, death.
**Acceptance criteria:**
- [x] All biological values stay within validated bounds (every mutator
      clamps to 0.0..=1.0; `Traits` clamps on construction; property
      test over 10,000 pseudo-random deltas)
- [x] An individual that dies stops being eligible for any further
      action (every mutator returns `Err(DeadIndividualError)` once
      dead, verified state is unchanged after a rejected update, and
      every mutator is checked, not just one)
**Verification:**
- [x] `cargo test -p biology` (10 passing, incl. the bounds property
      test and the full-mutator-rejection test)
**Dependencies:** Checkpoint A5
**Files:** `crates/biology/src/{lib,traits}.rs`,
`crates/identifiers/src/lib.rs` (added `IndividualId`, needed by B2.4)
**Estimated scope:** M

#### Task B2.2: `senses` crate — **DONE**
**Description:** Bounded, non-semantic observation encoding (~64 values:
8 internal + 32 visual + 16 auditory + 8 tactile). **Channel
breakdown stale as of a later round:** a `smell` channel (4 values)
was added afterward, with `visual` reduced 32→28 to keep the same
64-value total (`ENCODING_VERSION` bumped 1→2) — see
`docs/mechanics/senses.md` for the current real layout. The `~64
values` total and every acceptance criterion below are still accurate.
**Acceptance criteria:**
- [x] `Observation` contains no boolean/semantic shortcut fields —
      every field is `f32`/`[f32; N]` by construction (a structural, not
      just documented, guarantee: Rust has no runtime reflection to
      assert this directly, so the test suite instead asserts the exact
      64-value count and range via `all_values()`, which would drift if
      a field were added without updating it)
- [x] Encoding is versioned (`ENCODING_VERSION`, `is_compatible_encoding()`,
      with a negative test proving a mismatched version is detected)
**Verification:**
- [x] `cargo test -p senses` (5 passing)
**Dependencies:** B2.1, B1.1
**Files:** `crates/senses/src/lib.rs`
**Estimated scope:** S

#### Task B2.3: `motor` crate — **DONE**
**Description:** Primitive action set (MOVE/ROTATE/GRASP/RELEASE/
INGEST/REST/NO_OP) with world-side legality checks.
**Acceptance criteria:**
- [x] An illegal action (e.g. move into impassable terrain) is rejected
      by the world, not the brain (`evaluate_action` is the sole
      authority; found an impassable tile in a real generated region
      and asserted the move onto it is rejected)
**Verification:**
- [x] `cargo test -p motor` (5 passing: impassable-terrain rejection,
      legal-move position update, dead-individual rejection across
      every action kind, out-of-bounds rejection, rest/no-op no-move)
**Dependencies:** B2.1, B1.1
**Files:** `crates/motor/src/lib.rs`
**Estimated scope:** S

#### Task B2.4: Founder generation — **DONE**
**Description:** Generate 20 founders per inhabited region with
randomized genomes/traits and zero acquired knowledge, per `FIXED` mode.
**Acceptance criteria:**
- [x] Founders have no language, geography knowledge, or survival
      knowledge of any kind (`Founder` has no field capable of holding
      any — only id/region/traits/biology; verified each founder's
      biology matches the exact zero-knowledge baseline, not just "close
      to it")
- [x] Founder count/placement matches configured `FIXED` population mode
      (exactly `count` founders returned, all tagged with the requested
      region)
**Verification:**
- [x] `cargo test -p biology` (16 passing, incl. 6 founder-generation
      tests: fixed count/region, id uniqueness within and across
      regions, determinism, seed-sensitivity, zero-knowledge baseline)
**Dependencies:** B2.1, B2.2, B2.3
**Files:** `crates/biology/src/founders.rs`
**Estimated scope:** S

### Checkpoint B2 — **DONE**
- [x] Twenty founders per region exist, sense, and attempt actions the
      world legality-checks; no panics over N ticks (capstone proof:
      `crates/biology/tests/checkpoint_b2_population_run.rs` — 6 regions
      × 20 founders × 5,000 ticks each, real geography/biology/senses/
      motor integration, per-tick invariant assertions, zero panics)
- [ ] Review with human before proceeding to B3

**Retrofit pass (post-checkpoint, user-requested):**
- Docs: `docs/mechanics/{geography,ecology,biology,senses,motor}.md` —
  what's actually implemented + "how to tweak this", written against
  the real code, not aspirational spec text.
- Configurability added: `geography::NoiseConfig` (terrain roughness),
  `geography::TerrainThresholds` (classification calibration),
  `motor::MotorConfig` (impassable terrain set), `biology::LifespanRange`
  (lifespan clamp bounds for `Traits`/`generate_founders`). Each has a
  default-equivalence test proving the refactor didn't change existing
  behavior, plus a test proving the new knob actually does something.
  `ecology` and `senses` audited and left as-is with reasoning recorded
  in their docs (ecology's rate/capacity were already per-pool
  constructor params; senses' array lengths are compile-time type-level
  guarantees, not practically convertible to runtime config).
- Interface-driven design audited across all five crates: no new trait
  introduced. Reasoning (recorded in each doc): terrain generation,
  resource regeneration, and legality-checking are world-wide "laws of
  physics" with exactly one implementation needed at a time, not
  per-instance-pluggable the way `Brain`/`Transport`/`Storage` are —
  introducing a trait with a single implementation and no planned
  second one would be premature abstraction.
- All pre-existing tests pass unchanged; 12 new tests added for the
  configurability retrofit. `make build && make test && make lint`
  (incl. ESP32 cross-compile) clean throughout.

---

### B3 — Learning

#### Task B3.1: `Brain` trait + random-action control — **DONE**
**Description:** `trait Brain { decide, learn, snapshot }`; a
random-action implementation as the experimental control.
**Acceptance criteria:**
- [x] Random brain produces only legal `ActionIntent` values (world still
      enforces legality independently) — draws from `ALL_ACTIONS`,
      `motor` still enforces real legality independently
**Verification:**
- [x] `cargo test -p brain-random` (7 tests), `cargo test -p brain-api`
      (9 tests, shared trait/types/RNG)
**Dependencies:** B2.2, B2.3
**Files:** `crates/brain/api/src/lib.rs` (new — shared `Brain` trait,
`Experience`, `BrainSnapshot`, `ALL_ACTIONS`, `Xorshift64Rng`),
`crates/brain/random/src/*.rs`, `docs/mechanics/brain.md` (new)
**Estimated scope:** S

#### Task B3.2: Tabular SARSA — **DONE**
**Description:** State discretisation, bounded sparse Q-table, SARSA
update rule, configurable exploration/learning rate/discount.
**Acceptance criteria:**
- [x] Q-table memory stays bounded under sustained novel-state exposure
      (deterministic least-recently-written eviction, proven exact via
      a dedicated eviction-order test, not just "doesn't grow forever")
- [x] SARSA update matches the formula in the source spec, unit-tested
      against hand-computed examples (incl. the terminal-state rule:
      future value forced to 0 even when `next_action` is `Some`)
**Verification:**
- [x] `cargo test -p brain-tabular` (11 tests)
**Dependencies:** B3.1
**Files:** `crates/brain/tabular/src/*.rs`, `docs/mechanics/brain.md`
**Estimated scope:** M

#### Task B3.3: Reward calculation — **DONE**
**Description:** Reward from biological state deltas only (nutrition/
hydration/health/pain/energy), no civilisation-objective rewards.
**Acceptance criteria:**
- [x] Reward weights are configurable and versioned (`RewardWeights`,
      `REWARD_MODEL_VERSION`)
- [x] No reward term references anything outside biological state deltas
      — enforced at the type level: `calculate_reward` only takes a
      `BiologicalDelta`, which can only be constructed from two
      `BiologicalState` snapshots via `BiologicalDelta::between`
**Verification:**
- [x] `cargo test -p biology -- reward` (6 tests passing, incl. a
      cross-talk test proving each weight scales only its own term)
**Dependencies:** B2.1
**Files:** `crates/biology/src/reward.rs`,
`docs/mechanics/reward.md` (new)
**Estimated scope:** S

#### Task B3.4: `memory` crate — **DONE**
**Description:** Working memory, basic associative memory (sensory
signature → outcome), bounded spatial memory.
**Acceptance criteria:**
- [x] Memory capacity is bounded and heritable-capacity-ready — every
      type takes a `*Config` struct with a `capacity` field at
      construction (not wired to genome yet, but the field exists)
- [x] Oldest/weakest entries are evicted deterministically on overflow
      (working memory: oldest-first FIFO; associative/spatial: lowest
      strength/salience, tie-broken by oldest `last_used`/`last_visited`
      tick, then lowest insertion index)
**Verification:**
- [x] `cargo test -p memory` (15 tests passing, incl. capacity-bound,
      reinforcement-not-duplication, deterministic-eviction, and
      decay-makes-an-entry-evict-first cases)
**Dependencies:** B2.2
**Files:** `crates/memory/src/*.rs`, `docs/mechanics/memory.md` (new)
**Estimated scope:** M

Both tasks also retrofitted with the standing hardening requirements
from the start (mechanics docs above; configurable weights/capacities
rather than hardcoded constants; interface-design audited and declined
for both — reasoning recorded in each mechanics doc).

### Checkpoint B3
- [x] Both brain types run against real biology/ecology; reward signal
      reflects biological consequences only — closed by
      `crates/biology/tests/checkpoint_b3_brain_loop.rs`: a real
      on-policy SARSA tick loop wiring `geography`/`ecology`/`biology`/
      `senses`/`motor` through `brain_api::Brain::decide`,
      `biology::calculate_reward`, and `Brain::learn`, for both
      `TabularBrain` and `RandomBrain` (2 regions × 20 founders × 2,000
      ticks each, no panics/invariant violations). A direct,
      non-stochastic test also proves eating with food available scores
      a measurably higher reward than resting with none, using the real
      reward module. A brain that always proposes an illegal move is
      proven rejected by the world every time, never corrupting state.
      Scope note: this proves wiring + reward fidelity, not that learned
      behavior outperforms random — that's B5.3. Added a minimal
      single-pool-per-region `Ingest` mechanic as a placeholder; real
      spatial resource placement remains a future task.
- [ ] Review with human before proceeding to B4

---

### B4 — Generations & Geography

#### Task B4.1: `genome` crate — **DONE**
**Description:** Trait genes, sexual recombination, random mutation.
**Acceptance criteria:**
- [x] Given a fixed seed, recombination/mutation output is deterministic
- [x] Mutated genomes stay within valid trait bounds
**Verification:**
- [x] `cargo test -p genome` (10 tests, incl. negative cases: zero
      mutation rate never changes a gene regardless of perturbation
      size; mutated genes never drift past `max_perturbation`)
**Dependencies:** B2.1
**Files:** `crates/genome/src/lib.rs`, `docs/mechanics/genome.md`
**Estimated scope:** M
**Design note:** `Genome` is isomorphic to `biology::Traits`
(`from_traits`/`to_traits` is a lossless bijection) — no separate
genotype storage exists; any individual's current phenotype already
serves as a genome source. Configurable via `MutationConfig`
(`mutation_rate`, `max_perturbation`). No new trait introduced
(audited — see doc).

#### Task B4.2: `reproduction` crate — **DONE**
**Description:** Fertility, gestation, birth, genealogy tracking.
**Acceptance criteria:**
- [x] Offspring inherit recombined/mutated traits via B4.1
- [x] Offspring start with empty acquired memory (B3.4 state), not
      copied from parents — proven two ways: `give_birth`'s signature
      has no parameter of any memory type (structural, not an
      inference), and a test constructs real `memory` crate instances
      the way a caller would and confirms they start empty
- [x] Genealogy survives serialization round-trip
**Verification:**
- [x] `cargo test -p reproduction` (13 tests, incl. negative cases: dead/
      already-pregnant/below-fertility-threshold parents all rejected;
      birth attempted before gestation completes is rejected)
**Dependencies:** B4.1, B3.4
**Files:** `crates/reproduction/src/lib.rs`, `docs/mechanics/reproduction.md`
**Estimated scope:** M
**Known gap, not this task's job:** no energy/resource cost is charged
for pregnancy/birth yet (SPEC §25 says reproduction should consume
biological resources) — flagged in the mechanics doc as an honest
follow-up, not silently done.

#### Task B4.3: `migration` crate — **DONE**
**Description:** Boundary-crossing legality, cross-border sensory
exchange, migration transaction lifecycle (REQUESTED → SOURCE_FROZEN →
DESTINATION_PREPARED → COMMITTED → DESTINATION_ACTIVATED →
SOURCE_FINALISED), reusing A3's consensus for the ownership commit.
**Acceptance criteria:**
- [x] A migrating individual's full state (biology/brain/genome/memory)
      arrives intact at the destination — proven generically: the
      coordinator transfers an opaque `Vec<u8>` payload byte-for-byte
      (deliberately decoupled from genome/reproduction's exact struct
      shape, which was concurrently in flight); wiring the real
      serialized individual bytes through this path is a follow-up
      once B4.4's checkpoint/individual serialization exists.
- [x] An interrupted migration never duplicates or loses the individual
      (tested via fault injection on the transaction, reusing A2.3's
      `SimulatedNetwork::partition`/`heal` — a full partition, not a
      probabilistic loss rate, so the "never" is actually exercised)
**Verification:**
- [x] `cargo test -p migration` (13 tests: 10 boundary-legality unit
      tests + 3 integration tests — no-fault happy path, the
      partition/heal fault-injection proof, and a repeated-call
      idempotency check)
**Dependencies:** B3.2, B3.4, Checkpoint A3
**Files:** `crates/migration/src/{lib,boundary,protocol,coordinator}.rs`,
`crates/migration/tests/{support/mod,interrupted_migration_fault_injection}.rs`,
`crates/consensus/src/type_config.rs` (migration transaction FSM —
`RequestMigration`..`FinalizeMigrationSource`, extending A3.3's
management state machine), `docs/mechanics/migration.md`
**Estimated scope:** M (landed closer to L once the consensus FSM
extension and two-sided coordinator are counted — documented here
rather than silently absorbed)

#### Task B4.4: Checkpoint schema extension — **DONE**
**Description:** Extend A5.2's checkpoint format to include individual/
brain/genome/memory state, additive and versioned.
**Acceptance criteria:**
- [x] A full population (biology+brain+genome+memory) round-trips
      through checkpoint/restore identically — proven with a genuinely
      *trained* `TabularBrain` (not an empty default) and populated
      associative/spatial memory; restored brain's Q-values and memory
      predictions are asserted equal to the original, not just "bytes
      exist"
- [x] Schema version bump is explicit; old infra-only checkpoints remain
      distinguishable from population-inclusive ones — `Checkpoint`'s
      own Rust shape is unchanged; `schema_version` (1 = infra-only raw
      bytes, 2 = `RegionalPayload`-wrapped) is the discriminator, not
      payload-sniffing. A Phase-A-style checkpoint built via the
      untouched `Checkpoint::new` still decodes correctly under the new
      code (regression test included).
**Verification:**
- [x] `cargo test -p persistence -- checkpoint_population` (passes; 23
      total tests in the crate, 0 failing)
**Dependencies:** A5.2, B4.2, B3.2
**Files:** `crates/persistence/src/checkpoint.rs` (extended),
`crates/brain/tabular/src/lib.rs` (added `TabularBrain::from_snapshot`
— the real restore path; a snapshot alone with nothing to decode it
back into a working brain wasn't a genuine round-trip),
`crates/memory/src/{associative,spatial,working}.rs` (added
serde support — the data containers, not just their configs, needed it),
`docs/mechanics/checkpoint-population.md`
**Estimated scope:** M (landed as M+; needed a real brain restore path
and memory serde support, not just the checkpoint wrapper itself)
**Follow-up CLOSED:** `crates/migration/tests/interrupted_migration_fault_injection.rs`
now builds a real `IndividualRecord` (trained brain, populated memory,
genealogy), serializes it via `postcard`, and verifies field-for-field
and behavioral (`q_value`) equality after transfer, plus a negative
test for a truncated/empty payload failing decode cleanly. Production
`MigrationCoordinator` stays payload-agnostic by design; only
`migration`'s dev-dependencies gained a (dev-only) dependency on
`persistence`/`biology`/`reproduction`/`brain-api`/`brain-tabular`/
`memory`/`senses` to construct the test fixture. 14 tests in
`migration`, full workspace clean.

### B5 — Proof

#### Task B5.1: `experiment-api` — **DONE**
**Description:** Seeded experiment harness; records provenance (world
seed, config, brain implementation version, reward config).
**Acceptance criteria:**
- [x] Two runs with identical seed/config produce identical provenance
      records (`identical_seed_and_config_produce_identical_provenance`,
      direct `PartialEq`, not a hash/digest comparison)
**Verification:**
- [x] `cargo test -p experiment-api` (6 passing: identical-provenance,
      differing-seed, differing-architecture, live reward-model-version
      capture, postcard round-trip, region-seed-order preservation)
**Dependencies:** Checkpoint B3
**Files:** `crates/experiment-api/{Cargo.toml,src/lib.rs}`,
`docs/mechanics/experiment-provenance.md`
**Estimated scope:** S
**Note:** `reward_model_version` is read live from
`biology::REWARD_MODEL_VERSION`, not duplicated — can't silently drift.
No new trait introduced (data-recording concern, not a swappable
algorithm); mutation-config/hardware-platform/experiment-identifier
fields named in the source material are explicitly not yet implemented
— add them when B5.3 or later work actually needs to compare across
them, per `docs/mechanics/experiment-provenance.md`.

#### Task B5.2: Population integration test — **DONE**
**Description:** 20 founders/region, run for N ticks, assert no panics
or invariant violations; migration round-trips identity/state.
**Acceptance criteria:**
- [x] No panics, no resource invariant violations, no unbounded memory
      growth over N ticks — N=5,000, matching `checkpoint_b2_population_
      run`'s chosen scale; full 6 regions × 20 founders, both brain
      types
- [x] A migrated individual's post-migration state exactly matches its
      pre-migration state plus the expected transition — proven both
      incidentally (full-scale runs assert `migrations > 0` so the path
      is genuinely exercised, not just present) and directly (a
      dedicated test migrates an individual with real trained brain
      state and asserts id/traits/biology/generation/brain-snapshot
      bytes are bit-for-bit identical before vs. after, only
      region/position changing)
**Verification:**
- [x] `cargo test -p integration` (5 tests: tabular full-scale run,
      random-control full-scale run, reproduction/genealogy proof,
      exact migration state-preservation, true-world-edge negative
      case) — all passing, ~16-19s in debug, <1s in release
**Dependencies:** B4.3, B4.4
**Files:** `tests/integration/tests/population.rs`,
`tests/integration/Cargo.toml`, `docs/mechanics/{migration,
reproduction}.md` (brief integration notes added)
**Estimated scope:** M

**Follow-up (2026-11-29):** re-wired from the old shared-per-region
`ResourcePool` to real hunter-gatherer `ecology::ForagingGrid` — food
now lives on terrain-dependent tiles, individuals must navigate to it,
and `Ingest` restores `energy` as well as `hunger` (the previously
project-wide missing energy-restoration mechanic). All 5 tests still
pass unchanged; `tabular_sarsa_population_runs_at_full_scale...`
and `random_control_population_runs_at_full_scale...` now exercise a
genuine foraging problem instead of an ambient pool. See
`docs/experiments/learning-signal-diagnosis.md`
for the full history.

#### Task B5.3: Scientific comparison test — **DONE**
**Description:** Run matched seeds for random vs. tabular-SARSA brains
across multiple world seeds; report survival rate, lifespan,
reproductive success, with variance.
**Acceptance criteria:**
- [x] Report is generated and saved (not just printed) with per-seed and
      aggregate metrics (`docs/experiments/survival-learning-comparison.md`)
- [x] Report explicitly states whether tabular SARSA shows statistically
      measurable improvement over random — **it does not**: tabular
      SARSA performs measurably *worse*. Reported honestly as a
      negative finding per this criterion's own text, with plausible
      causes named (state discretisation, exploration-rate decay,
      shared-food-pool mechanics) and explicitly not root-caused —
      that's future work, not this task's job.
**Verification:**
- [x] `make experiment-compare SEED=<n>` (single-seed spot check mode)
      and `make experiment-compare` (full 5-seed mode, no SEED) both
      run for real
- [x] Manual review of the generated report (coordinator-reviewed)
**Dependencies:** B5.1, B5.2
**Files:** `applications/experiment-runner/src/{lib,main}.rs`,
`docs/experiments/survival-learning-comparison.md`, `Makefile`
**Estimated scope:** M
**Note — this task went through two real iterations, not one:**

*First pass* found a measurement bug (`survival_rate` was
`final_population/initial_population`, which exceeds 100% once
reproduction is live) and added a starvation/exhaustion-to-death
coupling scoped only to this crate — without it, nothing could die of
starvation within a 5,000-tick run regardless of brain quality, making
the comparison vacuous. That first run hit a floor effect (0% founder
survival for *both* brain types).

*Second pass* (coordinator-driven hardening, after explicit review of
the first pass's gaps) found and fixed two further real issues:
1. The starvation mechanic was only ever wired into this crate's local
   copy, not `crates/biology` itself — moved there for real
   (`biology::apply_metabolic_consequences`/`MetabolicConfig`), now
   used by every tick loop in the project (closes Criterion 4 fully,
   see below).
2. **A real bug**: a mother who died mid-gestation could still "give
   birth" when her timer elapsed, because the birth-processing loop
   never checked she was still alive — a dead-mother phantom birth.
   Fixed in both this crate and B5.2's `population.rs`, with a
   `debug_assert!` guard against regression.
3. A calibration sweep (seeds 100-104, 900-1100 ticks) found a sharp
   ecological-collapse cliff around tick 1,050 — the shared per-region
   food pool permanently crashes once consumption outpaces logistic
   regeneration (a genuine SPEC-§17.2 depletion dynamic). `DEFAULT_TICKS`
   is now 1,000 (inside the stable plateau before the cliff), replacing
   the original 5,000 — which is why reproductive success now reads
   ~0 for both brains (1,000 ticks is under the 2,000-tick gestation
   period), reported plainly in the regenerated report rather than
   hidden.

**Final, re-verified result:** founder survival rate — random 100.0%
± 0.0% vs. tabular SARSA 8.2% ± 4.7% (Welch's t = -43.77). The
negative finding holds, now on a methodologically sound footing (no
floor effect, no phantom births inflating either side).

### Checkpoint B5 — Phase B Complete

Honest Success Criteria tally against `SPEC-survival-learning.md`'s 9
criteria — **all 9 addressed, 8 clean passes + 1 honest negative
finding, zero partials:**

- **Pass (8):** 1 (founders, zero knowledge), 2 (sensing/acting/
  legality), 3 (finite/renewable resources, depletion), 4 (death by
  old age AND by sustained starvation/exhaustion — the latter via
  `biology::apply_metabolic_consequences`, now exercised by every tick
  loop in the project, not a one-off addition in a single consumer
  crate), 6 (sexual reproduction, trait inheritance, empty acquired
  memory, and dead mothers correctly never give birth), 7 (migration
  preserves identity/learned state, fault-injection-proven, wired to
  the real `IndividualRecord` type), 8 (full population checkpoint/
  restore round-trip with trained brain + populated memory), 9 (ESP32
  cross-compiles, build-only)
- **Satisfied, negative finding (1):** 5 — the criterion's own text
  accepts "clearly documents that it does not [show improvement]" as a
  valid outcome. The comparison ran for real, on a corrected
  methodology (real starvation mechanic, no phantom births, no floor
  effect), and documents a statistically clear result: tabular SARSA
  currently performs *worse* than random. This satisfies the letter of
  the criterion while revealing the brain isn't yet effective — a
  real, useful, unflattering finding, not swept under the rug.

- [x] All of `SPEC-survival-learning.md`'s Success Criteria 1–9
      addressed — 8 clean passes, 1 satisfied via an honest negative
      finding, zero partials remaining
- [x] Scientific comparison report produced, reviewed, and re-verified
      after the coordinator's hardening pass fixed two real bugs
- [ ] Human sign-off — this is the MVP completion gate, left for the
      user
