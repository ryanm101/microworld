# Genesis

A distributed artificial-life simulation: small populations of biological
individuals — each with bounded senses, primitive motor actions, and a
learning brain — are seeded into regions of a simulated world and left to
survive, forage, reproduce, and (hopefully) learn, with zero hand-coded
survival knowledge. Every region is designed to eventually run on its own
physical ESP32-S3 microcontroller, coordinated with its neighbors over a
real distributed consensus protocol; today it runs as a cluster of Linux
containers on a single dev host.

This is a research project, not a game: every claim in its specs and
experiment reports is meant to be backed by a real, reproducible
measurement, not an assumption. See [Current Status](#current-status)
below for an honest account of what's actually proven versus still open.

## What's actually running

- **10 (or 6) regional nodes**, each a real OS process holding its own
  population, terrain, and foraging state, reaching consensus over actual
  UDP with its peers via [`openraft`](https://github.com/datafuselabs/openraft).
- **A world observatory**: a Svelte frontend + Rust API reading real
  checkpoint/telemetry data — live ticking populations, historical replay,
  a narrated news feed of chronicle events, and per-region KPIs.
- **Individuals that sense, decide, move, forage, fight, trade, reproduce,
  migrate, and die**, driven by a pluggable brain architecture (today:
  tabular SARSA, live; linear/feed-forward/recurrent architectures exist
  and are tested but dormant — see
  [Current Status](#current-status)).

## Quick start

Requires Rust (stable, 2021 edition) and Podman + `podman-compose`.

```sh
# Build and test everything
make build-linux
make test

# Bring up a 6-region flat-grid simulation cluster
make cluster-up

# ...or the 10-region continent/island world instead (see docs/DEPLOYMENT.md)
make cluster-up-diagram

# Bring up the web observatory (independent of the simulation cluster)
make observability-up
```

Then open `http://localhost:8082` for the frontend (reading from
`http://localhost:8081`, the observatory API). Tear down with
`make cluster-down` / `make observability-down`; wipe and restart a dead
cluster with `make reset` / `make reset-diagram`.

See [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md) for the full command/flag
reference, both deployment topologies, and known operational gotchas.

## Repository layout

```
Cargo.toml              workspace root — see the crate table below
Makefile                 build/test/lint/cluster/experiment commands
specs/                    SPEC-*.md — one spec per feature area, written
                          before implementation (see docs/DEVELOPMENT.md)
tasks/                    plan-*.md / todo-*.md — implementation plans and
                          checklists derived from each spec
docs/
  ARCHITECTURE.md         how the pieces fit together
  DEVELOPMENT.md          workflow, conventions, testing discipline
  DEPLOYMENT.md           running it — both topologies, all the flags
  mechanics/              one doc per simulated mechanic (biology, brain
                          architectures, migration, communication, ...)
  experiments/             reports from `make experiment-*`, regenerated
                          by running the experiment, never hand-edited
  decisions/               ADR-style records of non-obvious infra choices
  hardware/                ESP32-S3 flash/memory budget, procurement
  reviews/                 point-in-time code/intention review reports
crates/                   ~30 library crates — see docs/ARCHITECTURE.md
applications/
  region-node/             the real OS-process simulation binary
  observatory-api/         read-only REST + WebSocket relay
  collector/               MQTT telemetry -> Postgres archiver
  experiment-runner/       scientific comparison harness (random vs.
                          learned behavior, acceptance-criterion checks)
  genesis-cli/             admin command surface (checkpoint, status)
platforms/
  linux/                   UdpTransport, FilesystemStorage, etc.
  esp32/                   same traits, ESP-IDF-backed (build-only today)
web/observatory/           Svelte 5 + TypeScript frontend
deployments/
  containers/              region-node compose projects (flat6 + diagram)
  observability/            Mosquitto + Postgres + collector + API + frontend
tests/integration/         cross-crate integration tests
```

## Architecture, in one paragraph

Every region runs the same `region-node` binary. Regions discover each
other over UDP, elect a leader via Raft, and agree on a single global tick
counter — no region advances its own simulation past a tick until every
other region has acknowledged finishing it, so the whole world stays in
lockstep. Within a tick, each living individual senses its surroundings,
its brain picks an action, the world enforces physical legality, and
biology/ecology update accordingly. A separate migration transport lets an
individual cross a region boundary (or a real maritime route) as a
replicated, leader-coordinated transaction. Everything observable — a
death, an election, a tool-assisted hunt, a migration — is recorded as a
read-only fact in that region's `chronicle` event log, which the
observatory reads and narrates; chronicle never feeds anything back into
the simulation. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the
real depth here (tick loop order, consensus/storage internals, brain
architectures, the two world topologies, checkpoint/backup/restore).

## Current status

Honest, not aspirational — this list changes as real measurements land:

- **Only `TabularBrain` is live.** `brain-linear`/`brain-feed-forward`/
  `brain-recurrent` and `evolution::structural_mutation` are real, tested
  crates with zero live callers — deferred, not rejected.
- **The headline "does learning help survival?" finding is a null, on
  solid footing after three rounds of recalibration** (see
  `docs/experiments/survival-learning-comparison.md` and
  [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for why that's a real result,
  not a bug).
- **A live 10-region deployment shows a bimodal founder-collapse
  pattern**: most regions that don't establish a self-sustaining
  population early go permanently extinct; a few reach real multi-
  generation reproduction and stay stable. A region nearing its own
  carrying capacity now sends a group migration event to reseed another
  region — mitigation, not yet a confirmed fix.
- **ESP32-S3 is build-only.** Cross-compiles today (`make build-esp32`);
  no physical board has run this yet. Memory budgets are pinned by real
  tests against the real PSRAM/SRAM numbers, not estimated.
- **The observatory is intentionally optional.** The simulation cluster
  and the observability stack are separate compose projects and never
  depend on each other being up.

## Where to look next

- New to the project? Start with [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- Want to run or deploy it? [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md).
- Want to contribute or extend a mechanic?
  [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), then the relevant
  `specs/SPEC-*.md` and `docs/mechanics/*.md`.
- Curious what's been empirically measured? `docs/experiments/`.
