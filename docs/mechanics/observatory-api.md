# Observatory API (`applications/observatory-api`)

Read-only REST + WebSocket relay over the observatory's Postgres archive
and MQTT broker, plus a separately-authenticated admin router shell.
Describes the code as it exists today (W3, hardened against the
`api-and-interface-design` skill's checklist in a follow-up pass).

## Error responses (`src/error.rs`)

Every error from every router (observation, replay, admin) is the same
shape:

```json
{"error": {"code": "NOT_FOUND", "message": "no world found for the given id(s)"}}
```

`code` is one of `INVALID_PARAMETER` (400), `NOT_FOUND` (404),
`UNAUTHORIZED` (401), `INTERNAL_ERROR` (500 — the real error is logged
server-side via `eprintln!`, never put in the response body). Before
this pass, `observation.rs` returned plain-text bodies, `admin.rs`'s
401 returned an empty body, and `replay.rs` misreported which field
was invalid via a repurposed `InvalidWorldId` variant — three different
shapes for three error paths. There's one `ApiError` enum and one
`parse_u64(raw, field)` helper now, used everywhere.

## What's actually implemented

### Observation router (`src/observation.rs`) — read-only

- `GET /worlds/:world_id/status` — latest row from `world_status_history`
  for that world, by `received_at DESC LIMIT 1`. `404` if none exist,
  `400` if `:world_id` isn't a valid non-negative integer.
- `GET /worlds/:world_id/clock/history?limit=N&before_id=M` — keyset-
  paginated rows from `world_clock_history`, newest first. `limit`
  defaults to 100, clamped to `[1, 1000]`. Response is
  `{"data": [{"id", "authorized_tick"}, ...], "next_cursor": <id>|null}`
  — pass `next_cursor` back as `before_id` to fetch the next (older)
  page; `next_cursor` is `null` once a page comes back shorter than
  `limit` (the signal that there's nothing older left). The cursor is
  the row's own `id` (a `BIGSERIAL`, guaranteed unique and strictly
  insertion-ordered) rather than `authorized_tick` or `received_at` —
  simulation ticks aren't an ingestion sequence, and two rows could
  theoretically share a timestamp. Before this pass the endpoint
  returned a bare array capped at `limit`, with no way to fetch
  anything past the first page.
- `GET /worlds/:world_id/ws` — WebSocket upgrade. Every message
  published to the real MQTT broker on `genesis/{world_id}/...` is
  relayed to the connected client as a binary frame, verbatim (the raw
  `postcard`-encoded payload, not re-decoded/re-encoded). Messages for
  other world ids are filtered out before the client ever sees them. A
  client disconnecting ends only that one relay task — `broadcast::Receiver`
  instances are independent, so other connected clients are unaffected.

`ObservationState` holds a `tokio_postgres::Client` (only ever `.query`/
`.query_opt`, never `.execute` with an `INSERT`/`UPDATE`/`DELETE`
anywhere in this module) and a `broadcast::Sender` fed by
`mqtt_relay::run` (a separate background task, started in `main.rs`,
which only subscribes — it never publishes). Neither field can be used
to mutate simulation state; this is a property of what the types can
do, not a convention someone could accidentally violate in a handler.

### Admin router (`src/admin.rs`) — separately authenticated

- `GET /admin/ping` — the only route right now, a placeholder proving
  the auth boundary works. Real admin command handlers
  (pause/resume/checkpoint/restore/...) belong to `genesis-cli`'s
  domain from Phase A and are not duplicated here.
- Auth: a `Bearer <token>` header checked against `AdminState.expected_token`
  via `axum::middleware::from_fn_with_state`, applied with `.route_layer`
  directly on the admin sub-router — **before** it's merged with the
  observation router in `build_app`. A request to an observation route
  never passes through this middleware at all; it isn't a shared
  handler branching on a permission check, it's a structurally separate
  middleware stack. `AdminState` holds only the expected token string —
  no database handle, no MQTT handle, nothing a future real handler
  could misuse even by accident.

### MQTT relay (`src/mqtt_relay.rs`)

One background task per server process: subscribes to `genesis/+/world/+`
and forwards every `(topic, payload)` pair into the `broadcast` channel
`observation::router` relays from. Read-only — this task has no
`publish` call anywhere.

## Naming convention

All JSON field/query-param names are `snake_case` (`world_id`,
`authorized_tick`, `before_id`), matching Rust/`serde`'s default and
this entire codebase's wire-format convention (`crates/protocol`,
`crates/telemetry`, every checkpoint type) — kept deliberately
consistent rather than switching to `camelCase` partway through just
because it's the more common REST-API convention elsewhere. There is
no mixed casing anywhere in this API's request or response shapes.

## How to tweak this

| Behavior | Where |
|---|---|
| Bind address/port | `GENESIS_OBSERVATORY_BIND` env var (default `127.0.0.1:8080`), read in `ApiConfig::from_env` |
| Postgres connection | `GENESIS_DATABASE_URL` env var |
| MQTT broker address | `GENESIS_MQTT_HOST` / `GENESIS_MQTT_PORT` env vars |
| Admin token | `GENESIS_ADMIN_TOKEN` env var (default is a dev placeholder, **not** a real credential scheme — see below) |
| Default/max history page size | `DEFAULT_HISTORY_LIMIT` / `MAX_HISTORY_LIMIT` constants in `observation.rs` |
| Which topics the WS relay subscribes to | `"genesis/+/world/+"` in `mqtt_relay.rs::run` |

**Not configurable, deliberately:** the admin auth scheme itself is a
single static bearer token, not a real session/credential system. This
is explicitly a placeholder to prove the structural separation exists
(SPEC-web-observatory.md §34.8's "no ordinary observatory control may
directly manipulate individuals or resources") — building real
authentication is out of scope for this phase and should happen before
any real admin command handler is added here.

## Interface-driven design: audited, no new trait introduced

`ObservationState`/`AdminState` are concrete structs, not trait objects
— there's exactly one observation backend (Postgres) and one admin auth
scheme (bearer token) in this phase, so a trait would have no second
implementation to justify it, following this project's established
pattern (see e.g. `docs/mechanics/materials.md`'s own audit). If a
second telemetry backend or auth scheme is ever needed to coexist with
this one, that's the point to introduce a trait — not before.

## Testing

Unit tests (`cargo test -p observatory-api`, no containers needed):
routing/validation logic (`observation.rs`), auth middleware behavior
with a mocked `tower::ServiceExt::oneshot` request (`admin.rs`).

Integration tests (`tests/observatory_api_integration.rs`, gated behind
`GENESIS_OBSERVABILITY_INTEGRATION=1`, requires `make observability-up`
first): real Postgres reads, real keyset pagination across two pages,
a real message published to real Mosquitto relayed over a real
WebSocket connection, and the admin-vs-observation auth boundary
against a live server — not mocks.

**Test-isolation note:** `cargo test` runs these `#[tokio::test]`
functions concurrently by default. `unique_world_id()` combines a
millisecond time bucket with an atomic counter — the time bucket alone
collided when two tests happened to start in the same millisecond
(caught by this pass's new pagination test stealing another test's
rows), the same bug *class* already found and fixed for MQTT client
ids in `telemetry::unique_client_id`. Any new test here needs a
genuinely unique id, not just "probably unique."
