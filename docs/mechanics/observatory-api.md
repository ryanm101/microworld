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
| `world_clock_history`/`world_status_history` row cap | `GENESIS_RETENTION_KEEP_ROWS` env var (default 50,000 rows per table), read by the separate `collector` binary, not this one — see `applications/collector/src/lib.rs::Archive::enforce_retention` |
| How often the retention sweep runs | `GENESIS_RETENTION_INTERVAL_SECS` env var (default 300), also `collector`-side |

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

## Running containerized

`observatory-api` and the frontend (`web/observatory`) are containerized
alongside Mosquitto/Postgres in `deployments/observability/compose.yaml`
(`Containerfile.observatory-api`, `Containerfile.frontend`), so
`make observability-up` now brings up the whole observation stack, not
just the broker/database:

- `observatory-api`: container port 8080, published on host **8081**
  (not 8080, to avoid colliding with a manually-run instance during
  development).
- frontend: served via nginx, container port 80, published on host
  **8082**. `VITE_API_BASE_URL` is baked in at build time (Vite resolves
  `import.meta.env.VITE_*` at build time, not runtime) pointing at the
  host-published API port — the browser reaches it from outside the
  Podman network, so it must be the host port, not the internal service
  name.
- Both Containerfiles use Podman/Buildah cache mounts
  (`--mount=type=cache`) on the cargo registry/target dir and npm's
  cache, matching `deployments/containers/Containerfile` (region-node),
  which got the same retrofit — a source-only change no longer forces a
  full dependency recompile. Verified: a trivial `observatory-api`
  source change dropped rebuild time from ~43s to ~10s (cargo step
  alone: 35s → 1.7s).

## Cognitive view (W4.2's last remaining gap, closed)

`GET /worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id/cognitive`
decodes an individual's real learned brain state from the same
checkpoint `IndividualDetail` already reads, into a
`brain_api::CognitiveSummary { architecture, learned_entries, per_action }`.

Each brain crate owns its own wire format and provides a `summarize`
function that decodes it *without* needing the original config (the
payload's own vector lengths are self-describing — `from_snapshot`
needs a config only to validate structural consistency, not to decode):

- `TabularBrain::summarize` — `learned_entries` is the real Q-table
  size; `per_action` is computed from `|Q|` across every visited state.
- `LinearBrain`/`FeedForwardBrain`/`RecurrentBrain::summarize` —
  `learned_entries` is always `None` (no discrete table notion);
  `per_action` summarizes the *trainable output layer*'s weight
  magnitude (feed-forward/recurrent's frozen hidden/reservoir layers
  aren't per-action, so they're not represented here).
- `Random` has no learned state at all — handled directly in
  `replay::summarize_brain`'s dispatcher (not in `brain-random` itself)
  rather than fabricating a fake summary.

### How to tweak this

- Per-action stats (`mean_abs`/`max_abs`/`min_abs`) are computed over
  absolute value, not signed value — change this in each crate's
  `summarize` if signed magnitude ever matters more than |magnitude|.
- The frontend's `CognitiveView.svelte` only renders the top 8 actions
  by `max_abs` (`TOP_N` constant) to stay legible — raw data for every
  action is already in the API response if a future view wants more.

Verified end-to-end (`cognitive_summary_reports_real_learned_state_from_a_genuinely_trained_brain`
in `tests/observatory_api_integration.rs`): a genuinely trained
`TabularBrain` → real checkpoint file → real HTTP request → real
decoded nonzero learned values, with the usual non-mutation proof.
