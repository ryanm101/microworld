# Architecture

This document explains how Genesis's pieces fit together: the distributed
consensus layer, the per-tick simulation loop, migration, the chronicle/
observability layer, the two world topologies, and the brain architecture
abstraction. For *why* a given design was chosen, see `docs/decisions/`
and the relevant `specs/SPEC-*.md`. For *how to run it*, see
[DEPLOYMENT.md](DEPLOYMENT.md).

## The region-node process

Every region — today, 6 or 10 of them, each meant to eventually be one
physical ESP32-S3 — runs the identical `applications/region-node` binary,
parameterized only by `--node-id` and its peer list. A region-node
process owns:

- its own population (`simulation_core::SimIndividual`s: biology, traits,
  brain, memory, interaction history)
- its own generated terrain/foraging/raw-material/fire/predator state
  (`simulation_core::RegionRuntime`)
- a real Raft (`openraft`) instance coordinating with every other region
- a real durable storage file (`crates/consensus`'s `GenesisStorage`) and
  a population checkpoint, both on local disk

Nodes discover each other over UDP using addresses that can be IP
literals or resolvable hostnames (container DNS in practice) — see
[DEPLOYMENT.md's peer-resolution section](DEPLOYMENT.md#peer-resolution-and-restarts)
for the real failure mode this had and how it's mitigated.

## Consensus and the global tick clock

`crates/consensus` wraps `openraft` with Genesis-specific storage
(`GenesisStorage`, an append-only durable log + periodic compaction) and
network (`GenesisNetworkFactory`/`NetworkShared`, real UDP RPCs via
`crates/transport`'s `ReliableChannel`). On top of Raft's replicated log
sits `crates/world-clock`'s lifecycle state machine
(`consensus::LifecycleState`):

```
Uninitialised -> Initialising -> Running <-> Pausing -> Checkpointing -> Paused -> Resuming
                                     \-> Maintenance / Recovering (fault paths)
```

The core guarantee: **no region advances its own simulation past tick N
until every required region has acknowledged finishing tick N.** Each
region reports completion over a dedicated, best-effort UDP side-channel
(`RegionTickReport`, deliberately not routed through Raft's own RPC
channel — see `region-node`'s own module doc for why mixing message
families on one channel was judged too risky to retrofit). The leader
only submits `AckTick` for a region once it holds real evidence that
region actually finished, never optimistically.

## The per-tick simulation loop

`RegionPopulation::advance_one_tick` (in `region-node/src/main.rs`) is the
real order of operations, every tick:

1. Regenerate food (`ecology::ForagingGrid::regenerate_all`) and advance
   fire fuel decay for every loaded region (home + preloaded neighbours).
2. For each living individual whose `.region` still equals this node's
   home region (one that already crossed a migration boundary is
   "frozen" — see below — and skipped here): sense, decide (brain), act,
   apply consequences (`simulation_core::advance_individual_one_tick`).
3. Resolve `Strike`/`PhysicalInteraction` consequences across the whole
   population (needs to see *pairs* of individuals, which the per-
   individual pass above can't).
4. Resolve `Vocalise` production/perception (`communication`).
5. Resolve passive imitation/observational learning (`social`), feeding
   both the chronicle-only `LeadershipWindow` and the real,
   gameplay-affecting `social::ElectionState` — kept deliberately
   separate (see `social::election`'s module doc).
6. Conception, then births (`reproduction`), capped at
   `carrying_capacity` (`founders_per_region * 2`).
7. **Group migration event check** (`handle_migration_event`): a region
   at ≥90% of its own carrying capacity sends ~a third of its population
   to a real topology neighbour in one coordinated departure, round-
   robining destinations across successive events. Reuses the same
   `.region`-flip + transactional-ship mechanism individual migration
   decisions already use — no new transport.
8. Prune corpses past their retention window.
9. Detect and record chronicle events from this tick's real state
   transitions.

## Migration

An individual can cross a region boundary two ways:

- **Land**: `migration::boundary::attempt_boundary_crossing` — purely
  local-position logic (is this individual standing at the edge, is the
  neighbour's corresponding tile passable), independent of how far apart
  the two regions' *global* origins actually are.
- **Water**: `simulation_core::attempt_maritime_crossing` — a real energy
  cost proportional to the route's declared `distance`
  (`migration::WaterRoute`), deducted from the individual's own energy;
  an individual that can't afford the crossing doesn't survive the
  attempt (see `specs/SPEC-world-topology-and-seafaring.md`).

Either way, once a crossing is legal, the source node locally flips the
individual's `.region` to the destination (freezing it from further local
simulation — see step 2 above) and the real cross-process handoff runs as
a replicated transaction:

```
Requested -> SourceFrozen -> DestinationPrepared -> Committed -> DestinationActivated -> SourceFinalised
```

`drive_migrations` (in `region-node`) drains this state machine every
loop pass on both the source and destination side; `IndividualMigrated`
is recorded as a chronicle fact by the destination once its own
transaction actually finalizes.

## Chronicle: read-only observability

`crates/chronicle` records *facts about what already happened* — a death
and its cause, an election, a migration, a tool-assisted hunt, an era
classification change, a group migration event — for the observatory to
read and narrate. Its own doc comment states the one invariant everything
else here is built to protect:

> **Chronicle can read simulation state; it can never write it.** No
> detected milestone, era, name, or narration may gate, unlock, or
> influence any simulation mechanic, brain reward, or action legality.

This isn't just a style guideline — `crates/chronicle`'s own test suite
parses its own `Cargo.toml` at build time and fails if it ever gains a
dependency on `simulation-core`, `region-node`, `consensus`, or `openraft`
(the crates that own or mutate live simulation/consensus state), so the
invariant can't quietly erode as the crate grows.

## Two world topologies

`migration::WorldTopology` is a logical adjacency graph (who's a land
neighbour, who's across a water route, and how far) — not a claim about
physical layout. Two concrete topologies exist:

- **`flat_six_region_grid()`** — the original 6-region, 3×2 grid, no
  water edges anywhere. `deployments/containers/compose.yaml`.
- **`diagram_reference()`** — 10 regions (A–J) across five landmasses
  (a 3-region founding continent, a 2-region second island, a 1-region
  remote island, a 3-region island group, and a 1-region outlier), with
  real water routes of varying calibrated distance between them.
  `deployments/containers/compose.diagram.yaml`.

Three *separate* things key off which topology is configured, and keeping
them consistent is an easy place to introduce a silent bug (it has
happened once already — see `docs/decisions/` history in the `geography`/
`region-node` commits):

1. **Adjacency** (`migration::WorldTopology`) — who can migrate to whom.
2. **Gameplay terrain** (`geography::generate_region_at`, called via
   `simulation_core::RegionRuntime::generate_at`) — what terrain tiles an
   individual actually forages on. Resolved from `--topology` via
   `resolved_region_origin`.
3. **Visual layout** (`geography::diagram_region_origin` vs.
   `geography::region_origin`) — where the frontend's World Map draws
   each region's box/terrain/individuals. Resolved the same way, on the
   `observatory-api` side.

All three now resolve from the same `--topology`/`GENESIS_TOPOLOGY`
input, but they are three independently-callable code paths, not one
shared source of truth — a future topology addition must update all
three deliberately.

## Brain architectures

`crates/brain/api` defines the shared trait every brain implements:

```rust
pub trait Brain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent;
    fn learn(&mut self, experience: &Experience);
    fn snapshot(&self) -> BrainSnapshot;
}
```

| Crate | Status | Notes |
|---|---|---|
| `brain-random` | live (control) | the experimental baseline every learning claim is measured against |
| `brain-tabular` | **live** | the only architecture any real deployed population actually runs — bounded sparse Q-table, state discretisation, SARSA |
| `brain-linear` | dormant | linear value approximation, one function per action — real, tested, zero live callers |
| `brain-feed-forward` | dormant | one hidden layer, `tanh` — real, tested, zero live callers |
| `brain-recurrent` | dormant | fixed random reservoir + readout — real, tested, zero live callers |
| `brain-genome` | dormant | heritable brain-architecture description; pairs with `evolution::structural_mutation` | 

"Dormant" means exactly that — built, unit-tested, and deliberately not
wired into `region-node`'s live tick loop, not rejected or broken. Picking
one up means writing the `region-node` wiring and, ideally, a real
measured comparison against tabular, the same discipline
`docs/experiments/` already holds every existing comparison to.

## Observability stack

Two independently-deployable systems that never require each other:

- **The simulation cluster** (`deployments/containers/`) — region-node
  containers. Optionally writes periodic replay snapshots to a host
  bind-mount (`data/replay-snapshots/`) that `observatory-api` reads.
- **The observability stack** (`deployments/observability/`) — Mosquitto
  (MQTT), Postgres, a collector bridging the two, `observatory-api`
  (read-only REST + WebSocket relay over the replay snapshots and
  Postgres), and the Svelte frontend.

`observatory-api`'s real endpoints:

```
GET  /worlds/:world_id/status
GET  /worlds/:world_id/clock/history
GET  /worlds/:world_id/ws                                              (WebSocket relay)
GET  /worlds/:world_id/map
GET  /worlds/:world_id/replay/:region_id/latest
GET  /worlds/:world_id/replay/:region_id/:tick
GET  /worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id
GET  /worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id/cognitive
GET  /worlds/:world_id/regions/:region_id/terrain
GET  /worlds/:world_id/regions/:region_id/chronicle/events
GET  /worlds/:world_id/regions/:region_id/chronicle/era
GET  /worlds/:world_id/regions/:region_id/chronicle/digest
GET  /admin/ping                                                       (token-authenticated)
```

The frontend (`web/observatory/`, Svelte 5 + TypeScript) has four tabs:
**Live** (polls the running cluster), **Historic** (queries persisted
replay snapshots, independent of whether the cluster is even still up),
**News** (narrated chronicle events), and **KPIs** (per-region survival/
learning/migration/leadership counts, all derived from the same
`/map` + `/chronicle/*` data the other tabs already read — no separate
measurement pipeline).

## Checkpoint and backup

Population checkpoints are written **atomically** (temp file + rename —
a plain `fs::write` can leave a truncated file if the process is killed
mid-write) both periodically during the run and once more on a clean
shutdown, plus a rotating backup history
(`population-backups/tick-{N}.checkpoint`, newest-first on restore,
falling through to an older one if the newest doesn't decode). See
`Args::population_checkpoint_out`'s doc comment in `region-node/src/
main.rs` for the full reasoning — this exists because an earlier
ungraceful container kill did lose several regions' accumulated
population history outright.

Consensus storage (`crates/consensus::GenesisStorage`) is a separate
durable file with its own compaction — see that crate's own doc comments
for the append-only + periodic-rewrite scheme, and
`DurableRecord::Applied`'s doc comment for a real bug that was found and
fixed here (a restart after any log purge used to panic unconditionally).
