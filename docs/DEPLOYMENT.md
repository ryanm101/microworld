# Deployment

Running Genesis today means a cluster of Podman containers on a single
dev host, one `region-node` process per region. This document covers
both world topologies, the full `region-node` CLI reference, the
observability stack, and the operational gotchas this project has
actually hit in practice.

## The two topologies

| | `compose.yaml` (flat6) | `compose.diagram.yaml` (diagram) |
|---|---|---|
| Regions | 6 | 10 (A–J) |
| Layout | flat 3×2 grid, no water | 5 landmasses linked by real water routes |
| Raft membership | 5 voters + 1 learner | 5 voters (0–4) + 5 learners (5–9) |
| `--topology` | `flat6` (default) | `diagram` |
| Commands | `make cluster-up` / `cluster-down` / `reset` | `make cluster-up-diagram` / `cluster-down-diagram` / `reset-diagram` |

Only one can meaningfully run at a time against the same observatory
stack (same world id, same `data/replay-snapshots/` directory) — bring
one all the way down before bringing the other up. Each has its own
network (`genesis-net` / `genesis-net-diagram`) and its own named
per-region data volumes, so they don't collide at the Podman level, just
at the "what is the observatory currently showing" level.

```sh
make cluster-up            # flat6, 6 regions
make cluster-up-diagram     # diagram, 10 regions, continents/islands
make cluster-down            # flat6 down (keeps volumes)
make cluster-down-diagram    # diagram down (keeps volumes)
make reset                    # flat6: down -v (wipes data!) + up --build
make reset-diagram            # diagram: down -v (wipes data!) + up --build
```

**`reset`/`reset-diagram` wipe per-region volumes** (Raft log,
population checkpoint) — use only when a population has permanently died
out with no recovery path, or consensus state needs a genuinely clean
slate. They do *not* touch `data/replay-snapshots/`, so the Historic tab
keeps showing the previous run after a reset.

## Bringing up the observatory

Independent of the simulation cluster — never required for it to run,
and vice versa:

```sh
make observability-up     # Mosquitto, Postgres, collector, observatory-api, frontend
make observability-down    # down -v
```

| Service | Port | Notes |
|---|---|---|
| Frontend | `http://localhost:8082` | Svelte app |
| Observatory API | `http://localhost:8081` | REST + WebSocket, see ARCHITECTURE.md for routes |
| MQTT (Mosquitto) | `1883` | |
| Postgres | `5432` | user/pass `genesis`/`genesis`, db `genesis_observatory` |

`observatory-api` reads `GENESIS_TOPOLOGY` (`flat6`/`diagram`, default
`flat6`) to resolve region origins for terrain/map rendering, and
`GENESIS_CHECKPOINT_DIR` to find replay snapshots. **These must match
whichever simulation compose project is actually running** —
`deployments/observability/compose.yaml` has no automatic way to detect
that from a separate compose project, so update it by hand when
switching topologies.

## `region-node` CLI reference

```
--node-id=<u64>                    required
--bind=<HOST:PORT>                   required — Raft RPC UDP socket
--migration-bind=<HOST:PORT>          required — migration transport UDP socket
--peer=<id>=<HOST:PORT>               repeatable — every other node's Raft address
--migration-peer=<id>=<HOST:PORT>     repeatable — every other node's migration address
--voters=<id,id,...>                   comma-separated Raft voter ids
--learners=<id,id,...>                 comma-separated Raft learner (non-voting) ids
--storage-dir=<path>                 required — consensus.log/incarnation/population.checkpoint live here
--bootstrap                            pass to exactly one node (the cluster former)
--topology=<flat6|diagram>             default flat6
--world-id=<u64>                     default 1
--founders-per-region=<u32>           default 20 (or $GENESIS_FOUNDERS_PER_REGION)
--max-q-table-entries=<usize>         default (see PopulationConfig) (or $GENESIS_MAX_Q_TABLE_ENTRIES)
--checkpoint=<path>                   consensus checkpoint to verify against --manifest at startup
--manifest=<path>                    global manifest for the above
--mqtt-host=<host>                    (or $GENESIS_MQTT_HOST) — telemetry publish, optional
--mqtt-port=<u16>                    (or $GENESIS_MQTT_PORT)
--population-checkpoint-out=<path>    where this region's population is periodically checkpointed
--population-checkpoint-interval=<u64> ticks between periodic writes, default 10
--population-backup-keep=<usize>      rotating backup count to retain, default 20
--replay-snapshot-dir=<path>           optional — periodic full snapshots for observatory-api's Historic tab
--replay-snapshot-interval=<u64>       default 10
--replay-snapshot-keep=<usize>        default 50
--peer-resolve-timeout-secs=<u64>     default 120 — see "Peer resolution and restarts" below
```

## Checkpoint and backup resilience

A region's population checkpoint is written **atomically** (temp file +
rename) both periodically (`--population-checkpoint-interval`) and on a
clean shutdown, with a rotating backup history alongside it
(`<storage-dir>/population-backups/tick-{N}.checkpoint`, up to
`--population-backup-keep` entries). On restart, if the primary file is
missing or fails to decode, the node falls back through backups
newest-first until one actually decodes, rather than immediately
bootstrapping a fresh population. This exists because an earlier
ungraceful container kill (a forced recreate) destroyed several regions'
accumulated population history outright under the old single-write,
non-atomic scheme — see `applications/region-node/src/main.rs`'s
`Args::population_checkpoint_out` doc comment for the full incident.

This does **not** cover consensus storage corruption (a separate file,
`<storage-dir>/consensus.log`) — see the next section.

## Peer resolution and restarts

Two related, now-fixed incidents are worth understanding if a cluster
restart ever looks like it's crash-looping again:

1. **Peer-DNS-resolution race on simultaneous cold start.** Every node
   resolves every other node's hostname at startup (full mesh); a tight
   timeout (originally 15s) occasionally wasn't enough for all N
   containers to come up and register DNS together, panicking whichever
   node timed out first — which then cascaded, since every other node
   waiting on *that* node also failed its own resolution in turn.
   `--peer-resolve-timeout-secs` (default 120s) gives real headroom.
2. **A real consensus-storage bug** (now fixed): a node's durable Raft
   log compacts/purges old entries as it runs, but the purge marker
   (`last_purged_log_id`) wasn't being restored across a restart — so
   *any* restart after at least one purge panicked unconditionally with
   `LogIndexNotFound`, not just occasionally under load. If you ever see
   that exact panic again, it's a consensus-storage regression, not an
   environmental flake — see `crates/consensus/src/storage.rs`'s
   `Inner::last_purged_log_id` doc comment.

Both compose files set `restart: on-failure` on region-node services, so
a node that does still crash comes back on its own rather than staying
dead until someone runs `podman start` by hand. `on-failure` never
fights an intentional `podman stop`/`podman-compose stop` (which exits
0).

**If a cluster-wide crash-loop ever needs manual recovery**, preserve
`population.checkpoint` (and `population-backups/`) while clearing
`consensus.log`/`incarnation` per affected region, then start every
region together in one command — a staggered start can race the same
peer-resolution window all over again:

```sh
podman run --rm -v <project>_region-N-data:/data alpine sh -c '
  cp /data/population.checkpoint /data/population.checkpoint.saved 2>/dev/null
  rm -f /data/consensus.log /data/incarnation
  mv /data/population.checkpoint.saved /data/population.checkpoint 2>/dev/null
'
podman start containers_region-0_1 containers_region-1_1 ... containers_region-9_1
```

## Known gotchas

- **`make reset`/`reset-diagram` never rebuild the observability stack.**
  They only rebuild the simulation cluster's own image. If you've
  changed `observatory-api`/frontend code, rebuild and restart those
  containers separately:
  ```sh
  podman-compose -f deployments/observability/compose.yaml build observatory-api observatory-frontend
  podman rm -f observability_observatory-api_1 observability_observatory-frontend_1
  podman-compose -f deployments/observability/compose.yaml up -d observatory-api observatory-frontend
  ```
- **Podman/netavark container restart on some hosts.** `podman stop`
  followed by `podman start` on the *same* container has, on at least
  one dev host, left that container's UDP connectivity to its peers
  silently broken even though every network-level fact (IP, MAC, ARP,
  DNS) checked out fine. If a restarted cluster looks healthy
  (containers up, sockets bound) but makes zero tick progress with no
  application-level explanation, this is worth suspecting — though the
  *last* time this exact symptom was investigated here, the real cause
  turned out to be two genuine application bugs (a report-send
  conditional gated wrong, and a one-shot no-retry UDP side-channel), not
  the infrastructure. Check the application-level explanation first.
- **Full container recreation** (`podman-compose down` + `up`, or
  `--force-recreate`) is a different operation from `stop`/`start` on the
  same container — prefer it for anything beyond a quick pause/resume,
  and always use a generous stop timeout (`stop -t 30` or more) so a
  node's shutdown path actually finishes before a `SIGKILL` arrives and
  risks an interrupted write.
