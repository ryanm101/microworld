# Spec: Genesis — Web Observatory

Depends on `SPEC-infrastructure.md` (world/cluster/management status) and
whatever simulation specs have landed by the time this is built
(`SPEC-survival-learning.md` at minimum). Purely observational — must
never influence the simulation. Status: **not started**, explicitly
deferred until the simulation itself is worth watching.

## Objective

Give external, read-only visibility into the running world: live and
historical telemetry over MQTT, a collector that archives it, a
Postgres-backed history, and a browser frontend for world/regional/
individual/cognitive inspection and historical replay — plus a
separately authenticated administration interface for pause/resume/
checkpoint/restore/etc. Telemetry loss must be tolerable (resync-based
repair); recovery-critical persistence data (owned by
`SPEC-infrastructure.md`) is not telemetry and has different loss
tolerance.

## Tech Stack

- Broker: Mosquitto (MQTT)
- Collector: Rust
- Backend API: Rust / Axum
- Historical DB: PostgreSQL
- Frontend: Svelte / TypeScript, rendering via PixiJS
- Live updates: WebSocket
- (Optional, later: Three.js for 3D — not in this spec's scope)

## Commands

- `make observatory-up` — broker + collector + API + Postgres + frontend
  dev server
- `make observatory-test`
- `make observatory-build`

## Project Structure

```
applications/
  collector/           subscribes to genesis/{world_id}/... topics,
                       writes to Postgres + binary archive
  observatory-api/      Axum REST + WebSocket, reads Postgres/archive,
                       separate authenticated admin router
web/observatory/         Svelte + PixiJS frontend
docs/schemas/            Postgres schema, MQTT topic reference
```

MQTT topic structure and admin/observation separation follow the source
doc's §33.3/§34.8 exactly — not re-derived here.

## Code Style

Observation-plane code must have no write path into simulation state.
Enforce this architecturally: the collector and API crates depend only
on read-side types/clients, never on `consensus`, `world-clock`, or any
simulation crate's mutable state.

## Testing Strategy

- Unit tests: MQTT topic parsing, schema validation, manifest validation.
- Integration tests: telemetry message loss → resync produces correct
  state; observatory failure (collector/API/frontend down) does not
  affect simulation tick progression (verified against
  `SPEC-infrastructure.md`'s running cluster).
- Security tests: unauthenticated requests cannot reach the admin router;
  admin commands are rejected without valid auth.

## Boundaries

- **Always:** keep the admin interface's authentication and topic
  namespace separate from ordinary observation; distinguish inferred/
  interpreted state (e.g. "apparent group") from ground-truth cognitive
  state in the UI.
- **Ask first:** any schema change to the MQTT envelope or Postgres
  schema that existing archives would need migrating for; enabling any
  write-capable admin action beyond the documented list (pause/resume/
  step/checkpoint/backup/restore/upgrade/replace-node/add-region).
- **Never:** let the observatory gate or block simulation progression;
  let ordinary (non-admin) observatory access mutate any individual or
  resource; present a model's inference as a known fact about an
  individual's internal state.

## Success Criteria

1. Browser renders world/regional/individual/cognitive views from live
   telemetry.
2. Dead individuals remain inspectable via historical archive.
3. Historical replay reconstructs observational state from daily full +
   hourly incremental snapshots without mutating the live world.
4. Observatory process failure (any of broker/collector/API/frontend)
   does not stop or degrade simulation tick progression.
5. Admin interface requires authentication; ordinary observation access
   cannot issue admin commands.

## Open Questions

- Whether this spec needs its own capability map (collector+DB vs.
  API vs. frontend each being independently testable) — likely yes,
  revisit at Plan phase for this spec specifically.
- Exact historical replay time resolution beyond hourly snapshots
  (source doc §34.7 notes this needs additional telemetry or
  deterministic replay) — resolve once simulation specs define what
  events are recorded.
