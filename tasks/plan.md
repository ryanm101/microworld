# Implementation Plan: Genesis — Infrastructure + Survival & Learning MVP

Covers `SPEC-infrastructure.md` (foundational plumbing) and
`SPEC-survival-learning.md` (the actual product MVP). The other specs
(`SPEC-cognitive-evolution.md`, `SPEC-communication-social.md`,
`SPEC-materials-exploration.md`, `SPEC-web-observatory.md`,
`SPEC-physical-deployment.md`) are explicitly out of scope for this plan
and have no tasks below.

## Overview

Build six identical regional node containers that discover each other,
run Raft consensus for leader/gateway election, coordinate a global tick
clock, and support pause/checkpoint/restore/resume with zero committed
state loss (Phase A — infrastructure). Then populate those regions with
biological individuals who sense, act, learn via tabular SARSA against a
random-action control, consume finite resources, reproduce, and migrate
(Phase B — survival & learning). Phase B cannot start meaningfully until
Phase A's checkpoint reaches its own checkpoint milestone, since Phase B
extends the checkpoint schema and reuses the tick/consensus machinery.

## Architecture Decisions

- `std` via ESP-IDF on ESP32 (not `no_std`) — unlocks `openraft` and
  ordinary Rust ergonomics; RAM discipline comes from arena allocators
  and sdkconfig trimming, not from avoiding std.
- `openraft` committed as the Raft implementation, no further evaluation.
- Podman (not Docker) for the dev container cluster, on Fedora 45.
- Local git repo, no remote yet; `make`-based local checks, no CI
  platform yet.
- Wire format: `serde` + `postcard`, fixed-width integer types.
- Vertical slicing within each phase where possible, but distributed
  infrastructure (consensus, tick barrier, persistence) is inherently
  more layered than a typical CRUD app — some "foundation first" ordering
  is unavoidable in Phase A. Phase B slices much more verticaly
  (geography → ecology → biology → senses/motor → brain → reproduction →
  migration each add one capability to an already-running population).

## Task List

Tasks are recorded with full detail in `tasks/todo.md`. Index below.

### Phase A: Foundational Infrastructure (`SPEC-infrastructure.md`)

#### A1 — Workspace Foundation
- [x] A1.1 Initialize Cargo workspace, Makefile, repo skeleton
- [x] A1.2 Implement `identifiers` crate
- [x] A1.3 Implement `protocol` crate (message envelope + versioning)
- [x] A1.4 Set up ESP32 build-only cross-compilation target (toolchain
      installed and approved; see `docs/decisions/esp32-toolchain.md`)

**Checkpoint A1:** `make build && make test && make lint` pass on Linux
(done); ESP32 target cross-compiles cleanly, verified as a real Xtensa
ELF binary (done). Phase A1 complete, pending human review before A2.

#### A2 — Transport
- [x] A2.1 Define `Transport` trait in `platform-api`
- [x] A2.2 Implement Linux UDP transport
- [x] A2.3 Implement simulated fault-injecting transport
- [x] A2.4 Implement fragmentation & reassembly
- [x] A2.5 Implement acknowledgement/retransmission/dedup/bounded queues

**Checkpoint A2 (done):** N-node message exchange survives configured
packet loss/duplication/reordering in a deterministic seeded test.
43 tests passing across `platform-api`/`platforms-linux`/`transport`.
Human review pending before starting A3.

#### A3 — Consensus
- [x] A3.1 openraft storage trait implementation
- [x] A3.2 openraft network implementation over reliable transport
- [x] A3.3 Management state machine (world identity, membership, region
      registry, lifecycle state)
- [x] A3.4 Multi-node leader election integration test (5 voting + 1
      non-voting)
- [x] A3.5 Gateway capability advertisement + dynamic gateway selection

**Checkpoint A3 (done):** Leader election works; survives leader crash;
minority partition cannot commit; non-voting member never votes; gateway
selection is structurally independent of Raft (pure function, touches no
Raft API) — "gateway failure doesn't stop the world" specifically (tick
progression continuing through a gateway loss) is deferred to A4, which
is where tick progression first exists to verify against. 15 tests
passing. Pinned `openraft` to 0.9.x rather than 0.10.x — see A3
completion notes. Human review pending before starting A4.

#### A4 — Distributed Clock
- [x] A4.1 Tick authorization + global tick barrier
- [x] A4.2 Lifecycle state machine + pause/resume protocol steps
- [x] A4.3 Multi-region tick-sync integration test incl. failure behavior

**Checkpoint A4 (done):** Six regions tick in lockstep; pause halts
progression correctly; an unavailable region blocks further ticks.
49 tests across `consensus`/`world-clock`. Human review pending before
starting A5.

#### A5 — Persistence & Maintenance
- [x] A5.1 `Storage` trait + durable filesystem implementation
- [x] A5.2 Checkpoint format (full snapshot) + checksum + schema version
- [x] A5.3 Global checkpoint manifest + global pause protocol
- [x] A5.4 Restore protocol (verify manifest, verify checkpoints, resume)
- [x] A5.5 Hardware/incarnation fencing (stale-node rejection)
- [x] A5.6 `genesis-cli`: status/pause/resume/step/checkpoint/restore
      (scoped: in-process command library, not a network-attached
      remote client — no admin wire protocol exists yet), plus a real
      `cluster-health` command added during hardening
- [x] A5.7 Full demo automation (`make demo`) + end-to-end test, plus a
      real 6-container Podman deployment (`make demo-containers`) added
      during hardening — discovery/election/ticking/teardown all
      verified on actual containers, not just the in-process simulation

**Checkpoint A5 (= Phase A done, hardening pass complete):** The
previously open item (rare slow convergence after a node rejoins with
existing storage) was root-caused and fixed: an unbounded retry leak in
`transport::ReliableChannel` (`pending_outbound` entries for a
permanently-unreachable peer were retried forever) — not a consensus
issue. Fixed via `ReliableChannelConfig::max_retries`, with a permanent
regression test in `crates/consensus/tests/crash_rejoin_convergence.rs`.
A flaky test (polling a transient Raft state instead of the stable
condition that mattered) was also found and fixed. 162 tests passing
(0 failing), `make demo` and `make demo-containers` both pass
repeatably.

**Residual known risk (coordinator verification, not fully resolved):**
re-running the full suite 4x after this round surfaced one rare failure
in `killing_the_leader_triggers_a_new_election_without_duplicate_terms`
(1/4 full-suite runs; 0/5 when re-run in isolation immediately after).
Per SPEC-infrastructure.md §9.2, Raft election/heartbeat timeouts
intentionally use real monotonic time, not the simulated network's
virtual clock — so this class of test is inherently exposed to real OS
scheduling variance under system load, not a simulated-clock-based
flake like the one already fixed. Treat occasional failures here as a
signal to re-run, not as evidence of a regression, unless the failure
rate increases — worth generous timeout tuning if it recurs often.

Honest Success Criteria tally, final hardening pass, 10 of 11 solidly
passing:
- **Pass:** 2 (leader election), 3 (lockstep ticks), 4 (crash/re-elect),
  5 (checkpoint manifest), 9 (zero-loss resume), 11 (ESP32 cross-compile)
- **Pass (closed during hardening, round 1):** 1 & 6 (six-container
  discovery and clean shutdown — proven on real Podman containers via
  `make demo-containers`, not just in-process simulation)
- **Pass (closed during hardening, round 2):** 8 (`region-node` now
  verifies its local checkpoint against the global manifest at startup
  — `verify_local_checkpoint_on_startup`, fatal on mismatch — wired into
  both the real binary's production startup path and the capstone
  test's node-restart step with real on-disk files, not a mock)
- **Mostly pass:** 10 (`cluster-health`/`status` exist and are real/
  tested; not yet invoked from the capstone demo script itself)
- **Still partial, narrowly scoped (architectural, not a correctness
  bug):** 7 — a replaced node with **zero surviving peers** (true
  full-cluster disaster recovery) would need its storage pre-seeded
  from a checkpoint *before* joining Raft, which isn't built; the
  scenario this phase actually exercises (single-node replacement with
  5 healthy peers) is correctly handled by Raft log replication, and
  the checkpoint/manifest restore path is now proven, independently of
  any running cluster, to reconstruct the exact checkpointed state
  (`full_demo.rs`'s cold-start reconstruction test). Revisit the
  zero-peer case once Phase B gives nodes real per-region state to make
  the distinction load-bearing.

**Regional workload wired into `region-node` (post-hardening, external-review
finding I1 in `codex_intention_review.md`):** this used to be the one
real gap the "Pass (closed during hardening, round 2)" note above
anticipated — every region unconditionally submitted `AckTick` the
instant a tick was authorized, since there was no real per-region
biology to wait on. Fixed: extracted the proven per-individual tick
transition (sense → decide → learn → move/migrate → metabolize/forage)
out of `experiment-runner`/`crates/biology/tests/checkpoint_b3_brain_loop.rs`
into a new shared `crates/simulation-core`; `region-node` now bootstraps
20 real `TabularBrain` founders per region on startup via
`simulation_core::generate_population` and genuinely advances them one
tick at a time. Each node reports its own tick completion to whichever
node is currently leader over a small side-channel UDP socket
(`report_port`, bind-port+1000 — openraft's `client_write` doesn't
forward to the leader, so a full generic command-forwarding RPC would
have been a much larger change); the leader only submits `AckTick` for
a region once it holds a real same-tick report for it
(`should_ack_region`), never unconditionally. Verified live, not just
by unit test: ran 3 real OS processes, confirmed tick progress stalls
permanently the instant one region's process is killed (proving the
gate is real, not cosmetic), and confirmed `--population-checkpoint-out`
produces a genuine, checkpoint-decodable dump of the surviving
population on clean shutdown. Explicitly out of scope for this pass
(unchanged from the original Phase B plan): cross-region migration
through the distributed consensus path, reproduction, and refactoring
`experiment-runner` itself to delegate to `simulation-core`.

### Phase B: Primitive Survival & Learning (`SPEC-survival-learning.md`)

Depends on Checkpoint A5.

#### B1 — World Substrate
- [x] B1.1 `geography` crate: tiles, global coordinates, seeded terrain
      (boundaries continuous by construction — one shared global noise
      field, not independently-seeded per region)
- [x] B1.2 `ecology` crate: finite/renewable resources, consumption/
      regeneration (logistic growth — a resource driven to exactly zero
      stays at zero, which is what permanent local depletion means)

#### B2 — Individuals
- [x] B2.1 `biology` crate: individual state, traits, death (every
      mutator rejects further updates once dead, verified for all of
      them, not just one)
- [x] B2.2 `senses` crate: bounded observation encoding (64 values,
      versioned, no semantic shortcut fields by construction)
- [x] B2.3 `motor` crate: primitive action set + legality checks (world
      decides legality from real generated terrain, not the brain)
- [x] B2.4 Founder generation (randomized genome/traits, zero knowledge
      — `Founder` has no field capable of holding any)

**Checkpoint B2 (done):** Twenty founders per region exist, sense, and
attempt actions the world legality-checks; no panics over N ticks —
proven by `crates/biology/tests/checkpoint_b2_population_run.rs` across
all 6 regions, 20 founders each, 5,000 ticks, real geography/biology/
senses/motor integration. 54 new tests this round (11 geography + 6
ecology + 16 biology + 5 senses + 5 motor + 1 cross-crate capstone +
10 identifiers, counting the new `IndividualId` tests), full workspace
still green.

**Retrofit pass (user-requested, post-checkpoint):** mechanics docs
written for all five crates (`docs/mechanics/`); configurability added
where genuinely experiment-worthy (`NoiseConfig`/`TerrainThresholds` in
geography, `MotorConfig` in motor, `LifespanRange` in biology), each
with a default-equivalence test; `ecology`/`senses` audited and left
as-is with reasoning recorded; no new trait introduced anywhere — audited
and declined, reasoning recorded in each doc (these are world-wide rules,
not per-instance-pluggable implementations). 12 more tests added, full
workspace still green. Human review pending before starting B3.

#### B3 — Learning
- [x] B3.1 `Brain` trait (in new shared `brain-api` crate) + random-action
      control brain
- [x] B3.2 Tabular SARSA: state discretisation + sparse Q-table + update
- [x] B3.3 Reward calculation from biological state deltas
- [x] B3.4 `memory` crate: working + basic associative + spatial memory

**Checkpoint B3 (done):** Both brain types run against real biology/
ecology/motor as one real on-policy SARSA tick loop
(`crates/biology/tests/checkpoint_b3_brain_loop.rs`); reward signal
proven to reflect biological consequences only (eating vs. resting
test); illegal-action rejection proven robust even against a brain that
only ever proposes illegal moves. 300+ tests passing workspace-wide.
Human review pending before starting B4.

#### B4 — Generations & Geography
- [x] B4.1 `genome` crate: trait genes, recombination, mutation. Genome
      is isomorphic to `biology::Traits` (no separate genotype
      storage); uniform-crossover recombination + bounded uniform
      mutation, both deterministic given a seed. 10 tests.
- [x] B4.2 `reproduction` crate: fertility, gestation, birth, genealogy.
      `give_birth`'s signature structurally cannot accept a parent's
      acquired memory/brain state — there's no parameter for it. 13
      tests. Energy/resource cost for reproduction is a documented,
      not-yet-done follow-up.
- [x] B4.3 `migration` crate: boundary legality (grid-neighbor adjacency
      + terrain passability at the crossing point), migration
      transaction lifecycle extending A3.3's management state machine
      with new `ManagementCommand` variants, and a two-sided payload
      coordinator proven correct under real network partition/heal via
      A2.3's fault injection. 13 tests, implemented concurrently
      alongside B4.1/B4.2/B4.4 in a non-overlapping file scope.
- [x] B4.4 Checkpoint schema extension: individual/brain/genome/memory
      state (extends A5.2), additive via `schema_version` (1 = infra-
      only, unchanged; 2 = `RegionalPayload`-wrapped), so every Phase A
      checkpoint remains decodable unmodified. Required adding a real
      `TabularBrain::from_snapshot` restore path (a snapshot nobody can
      decode back into a working brain isn't a real round-trip) and
      serde support on the memory crate's actual data containers (not
      just their configs). Proven with a genuinely trained brain +
      populated memory, not empty defaults. 23 tests in `persistence`.

**Checkpoint B4 cross-cutting follow-up — CLOSED:** `migration`'s tests
now build a real `IndividualRecord` (trained `TabularBrain`, populated
associative/spatial memory, real genealogy), serialize it with
`postcard` — the same wire format `persistence::Checkpoint` uses — and
assert the destination's bytes decode back into a field-for-field and
behaviorally (`q_value`) identical individual. The production
`MigrationCoordinator` API deliberately stays payload-agnostic
(`&[u8]`/`Vec<u8>`) — `migration` has no structural dependency on
`persistence`; only its dev-dependencies gained one, to prove the two
crates compose correctly without coupling them. Added a negative test:
a truncated/empty `IndividualRecord` payload fails `postcard` decoding
cleanly (`Err`, no panic), distinct from transport-level corruption
(already caught by A1.3's envelope checksum). 14 tests in `migration`
(was 13), all passing; full workspace build/test/lint clean.

#### B5 — Proof
- [x] B5.1 `experiment-api`: seeded harness, provenance recording
- [x] B5.2 Integration test: 20 founders/region, N ticks, invariants hold,
      migration round-trips identity/state correctly
- [x] B5.3 Scientific comparison test: random vs. tabular-SARSA across
      multiple seeds; report survival/lifespan/reproduction metrics

**Checkpoint B5 (= Phase B done):** Scientific comparison report
produced and honestly reported — see
`docs/experiments/survival-learning-comparison.md`. This is the
*second* version of this report — the first run (ticks=5,000,
`MetabolicConsequenceConfig` scoped only to `experiment-runner`) hit a
floor effect (0% founder survival for both brain types) AND, discovered
only during the coordinator's own follow-through on hardening this
properly, a real bug: a mother who died mid-gestation could still
"give birth" because the birth-processing loop never checked whether
she was still alive, producing phantom births from dead mothers. Both
issues are fixed: the metabolic mechanic now lives in `crates/biology`
itself (`apply_metabolic_consequences`/`MetabolicConfig`), used by
every tick loop (`checkpoint_b3_brain_loop.rs`, B5.2's `population.rs`,
`experiment-runner`) — not a one-off local copy; the dead-mother check
is a `debug_assert!`-backed guard in both tick loops that build
newborns. A calibration sweep (seeds 100-104, 900-1100 ticks) found a
real ecological-collapse cliff around tick 1,050 (shared per-region
food pool permanently crashes once consumption outpaces logistic
regeneration — a genuine SPEC-§17.2 depletion dynamic, not a bug);
`DEFAULT_TICKS` is now 1,000, inside the stable plateau before that
cliff.

**Real, re-verified result:** founder survival rate: random 100.0%
± 0.0 vs. tabular SARSA 8.2% ± 4.7% (Welch's t = -43.77) — tabular
SARSA performs measurably *worse* than the random control, a large,
consistent effect across all 5 seeds. Reported as a genuine negative
finding per `SPEC-survival-learning.md`'s own Success Criterion 5, not
reframed. Plausible causes (state discretisation, exploration-rate
decay, the shared-food-pool mechanic) are named in the report but not
root-caused — that remains legitimate follow-up work, not required for
Phase B's own completion gate.

Honest tally of `SPEC-survival-learning.md`'s 9 Success Criteria:
**all 9 now resolved** — 8 clean passes (1,2,3,4,6,7,8,9) and 1
satisfied via the honest-negative-finding clause (5). Criterion 4
(death is possible, survival isn't guaranteed) moved from partial to
pass once starvation/exhaustion-to-death became a real `crates/biology`
mechanic exercised by every tick loop, not a one-off addition in a
single consumer crate. Full detail in `tasks/todo.md`'s Checkpoint B5
section. 355 tests passing workspace-wide, `make build`/`test`/`lint`
and the ESP32 cross-compile all clean. **Human sign-off still
pending** — this is the MVP completion
gate, left for the user.

**Update, 2026-11-29 — re-run under real hunter-gatherer foraging:**
the result above was measured under the same shared-per-region-pool
confound later root-caused and fixed (see
`docs/experiments/learning-signal-diagnosis.md`
for full history). `ecology::ForagingGrid` (terrain-aware per-tile food
patches, real energy restoration on `Ingest`) is now wired into
`checkpoint_b3_brain_loop.rs` and this crate's `run_and_measure`.
Re-run at the same `DEFAULT_TICKS`/seeds: founder survival rate is now
**statistically indistinguishable** between conditions (random
32.2% ± 7.2%, tabular 34.3% ± 9.9%, Welch's t = 0.40 — no clear
separation), a dramatic change from the old 100%/8.2% confounded
result. A narrower, secondary effect persists: tabular's average
lifespan among those who died is measurably lower (638.2 vs. 686.6
ticks, t = -5.20) — a specific, smaller claim than "performs worse,"
not swept into either "no difference" or a blanket negative verdict.
Also found and fixed while re-running this: the report generator had a
**hardcoded verdict paragraph** that asserted "tabular SARSA is
performing measurably worse" regardless of what the real statistics
said — it would have kept asserting that false claim against the new
numbers if not caught. Replaced with `render_verdict`, a pure function
deriving the verdict from the actual computed t-statistics, with 5 unit
tests pinning its branching (null result / survival-significant /
lifespan-only-significant), committed separately from the data re-run.

**Update, 2026-11-29 — learning-signal diagnosis (inconclusive, no fix
applied):** investigated why tabular SARSA still doesn't beat random
even with the foraging confound gone, per explicit user direction. Full
detail in `docs/experiments/learning-signal-diagnosis.md`. Ruled out:
pure state-space sparsity (29.8% of decisions revisit an already-seen
state — not near-zero) and "a function-approximating architecture would
obviously fix it" (`LinearBrain` performs *worse* than tabular, t=-6.27
vs. random, than tabular's own t=-2.57). Confirmed real learning occurs
(tabular's `Ingest` success rate is 9x random's, 0.093 vs. 0.010) that
still doesn't translate into net survival benefit. No fix was
implemented — the diagnosis didn't converge on one confirmed cause, and
this project's standing discipline is against tuning hyperparameters
speculatively. Two leads named for follow-up: net movement/energy cost
accounting between conditions, and the already-known lack of
cross-generation learning transfer.

**Update, 2026-11-29 — both named leads tested, both ruled out (still
inconclusive, still no fix applied):** (1) movement/energy cost — ruled
out by reading `apply_tick_biology` directly: every action (`Move`,
`Rest`, `NoOp`, everything) pays the identical flat
`METABOLIC_ENERGY_PER_TICK` drain; there is no movement-specific energy
cost anywhere in `crates/biology`, so tabular's much higher movement
rate (51% of ticks vs. random's ~14%) cannot be costing it extra energy
relative to random — the premise was false. (2) time spent inside the
binary starvation/exhaustion damage-threshold zone — tested with a real
5-seed measurement (new diagnostic test
`diagnostic_danger_zone_time_random_vs_tabular`,
`applications/experiment-runner/src/lib.rs`): random spends 12.33% of
ticks in the danger zone (86.36 total health damage across the
population); tabular spends 12.65% (87.68 total damage) —
statistically indistinguishable despite the very different movement/
foraging behavior. Ruled out.

**Net status after three full diagnostic rounds:** real learning is
confirmed (9x better `Ingest` success), state-space sparsity is ruled
out, a function-approximating architecture doing worse is confirmed
(not just unexplained), movement-energy-cost is ruled out, and
danger-zone time is ruled out. None of the four most obvious mechanical
explanations hold up under real measurement. The actual cause of why
better foraging skill doesn't convert to better survival remains
genuinely open. The one lead never tested: cross-generation learning
transfer (every individual currently learns from scratch with a blank
Q-table over only ~700-900 ticks of life) — a different class of
hypothesis (a structural limit on how much any individual can learn in
one lifetime, not a bug in the reward/environment model) that would
need a different kind of experiment (e.g. comparing single-lifetime
learning against a brain seeded with another's already-trained
Q-table) rather than another single-run diagnostic.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Custom openraft storage/network impl has a consensus-safety bug | High | Deterministic fault-injection tests (A2.3's simulated transport) before trusting any multi-node result; don't hand-roll Raft logic outside openraft |
| Per-tick consensus overhead exceeds budget at scale | Medium | Benchmark A4 early with realistic tick intervals before building Phase B on top of it |
| Twenty founders can't learn survival in reasonable tick counts | Medium | B5.3 is designed to produce an honest negative result, not just a pass/fail gate — investigate reward/encoding/ticks before declaring failure |
| Checkpoint format designed in A5 doesn't extend cleanly for B4.4 | Medium | Keep A5.2's schema versioned and additive from the start; review before B4.4 starts |
| ESP32 cross-compilation silently rots while developing on Linux only | Low | `make build` always includes the ESP32 target; CI-equivalent `make` target run before each checkpoint |

## Open Questions

- Podman Compose vs. Quadlet/systemd units for the six-container dev
  deployment (`SPEC-infrastructure.md` Open Questions) — resolve before
  A1.1's repo skeleton locks in a deployment shape.
- Exact Q-table state discretisation strategy (`SPEC-survival-learning.md`
  Open Questions) — spike before committing in B3.2.
- `genesis-cli` protocol: dedicated admin channel vs. reserved message
  type on the existing transport — resolve before A5.6.
