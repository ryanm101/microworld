# Task List: Genesis — Web Observatory

Index in `tasks/plan-web-observatory.md`. Spec: `SPEC-web-observatory.md`.

---

## W1 — Telemetry foundation

#### Task W1.1: Topic structure + `TelemetryMessage` wire types — **DONE**
**Description:** `genesis/{world_id}/world/status` and
`genesis/{world_id}/world/clock` topics + matching `serde`/`postcard`
message types. Region/Individual/History topics deferred to when a
collector exists to consume them meaningfully.
**Acceptance criteria:**
- [x] Message round-trips through postcard byte-for-byte
- [x] Topic string helper produces the exact `genesis/{world_id}/...`
      format from the source spec's §33.3 convention
**Verification:** `cargo test -p telemetry` (9 tests passing)
**Dependencies:** None. `TelemetryLifecycleState` is an independent
mirror of `consensus::LifecycleState`'s variants, not a reuse — this
crate has no dependency edge to `consensus` at all (see Checkpoint W1).
**Files:** `crates/telemetry/src/{topic,message}.rs`
**Estimated scope:** S

#### Task W1.2: `TelemetrySink` trait + bounded in-memory test double — **DONE**
**Description:** `trait TelemetrySink { fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), TelemetryError>; }`, mirroring `Transport`/`Storage`. `InMemorySink` test double for use until a real MQTT client is wired (W2.3).
**Acceptance criteria:**
- [x] Oversized payload (over a configured max) is rejected before
      publish, not silently sent
- [x] `InMemorySink` records exactly what was published, for test
      assertions
**Verification:** `cargo test -p telemetry` (included in the 9 above)
**Dependencies:** W1.1
**Files:** `crates/telemetry/src/sink.rs`
**Estimated scope:** S

#### Task W1.3: Minimal emission hook in `region-node` — **DONE**
**Description:** `region-node` calls a `TelemetrySink` (an `InMemorySink`
for now — no real broker exists) to emit `WorldStatus`/`WorldClock` on
relevant transitions. Minimal, clearly-scoped addition — does not change
`region-node`'s actual consensus/tick logic.
**Acceptance criteria:**
- [x] A running node emits a `WorldClock` message when its tick advances
- [x] Telemetry emission failure (sink full/rejecting) does not crash or
      block the node's real tick progression — read Boundaries: the
      observatory must never gate simulation progression (proven with a
      sink that always rejects; `emit_telemetry` has no error path for
      a caller to even observe, let alone propagate)
**Verification:** `cargo test -p region-node` (10 tests passing, 3 new)
**Dependencies:** W1.2
**Files:** `applications/region-node/src/main.rs`,
`applications/region-node/Cargo.toml` (new `telemetry` dependency)
**Estimated scope:** S

### Checkpoint W1 — done
- [x] Telemetry types round-trip; oversized/malformed payloads rejected
      before publish
- [x] `crates/telemetry` has zero dependency on `crates/consensus`
      (`cargo tree -p telemetry` shows no `consensus` edge) — the
      read-only boundary is enforced by dependency graph, not convention
- [x] Telemetry emission failure never blocks tick progression
- [ ] Telemetry emission failure never blocks tick progression

---

## W2 — Collector

#### Task W2.1: Postgres schema design
**Description:** Design (not yet apply — no Postgres instance) the
schema for world/region/individual history per the source spec's
historical-record intent. Document in `docs/schemas/`.
**Acceptance criteria:**
- [ ] Schema covers world status history, region population/health
      history, at minimum
**Verification:** manual review (no DB to run migrations against yet)
**Dependencies:** None
**Files:** `docs/schemas/postgres-schema.sql`, `docs/schemas/README.md`
**Estimated scope:** S

#### Task W2.2: Collector subscribe+archive logic (test-double broker/DB)
**Description:** `applications/collector` subscribes via a broker
abstraction (test double for now) and archives via an `ArchiveStore`
trait (in-memory/file-based test double for now), proving the logic
without needing Mosquitto/Postgres installed.
**Acceptance criteria:**
- [ ] A published telemetry message is correctly archived and
      retrievable
- [ ] A malformed/corrupted message is rejected, not archived as garbage
**Verification:** `cargo test -p collector`
**Dependencies:** W1, W2.1
**Files:** `applications/collector/src/*.rs`
**Estimated scope:** M

#### Task W2.3: Real Mosquitto + Postgres wiring — **BLOCKED**
**Blocked:** needs explicit approval to install Mosquitto and
PostgreSQL on this machine (same rule as the ESP32 toolchain). Not
started.
**Dependencies:** W2.2, human approval
**Files:** TBD

---

## W3 — Observatory API — **done**

- [x] W3.1 Axum REST read endpoints — `GET /worlds/:id/status`
      (latest row, 404 if none), `GET /worlds/:id/clock/history?limit=N`
      (default 100, clamped to [1,1000]). `400` on a malformed
      `:world_id`. Verified against real Postgres rows.
- [x] W3.2 WebSocket live relay — `GET /worlds/:id/ws` relays every
      MQTT message published on `genesis/{id}/...` to the connected
      client as a binary frame, filtered by world id. Verified against
      a real message published to real Mosquitto and received over a
      real WebSocket connection — not mocked.
- [x] W3.3 Separately authenticated admin router — `/admin/ping`
      placeholder shell, bearer-token auth applied via `route_layer`
      directly on the admin sub-router before merging, so an
      observation request structurally never passes through it.
      Verified: observation route reachable with zero auth (a 404 is
      not a 401), admin route rejects with no/wrong token and succeeds
      with the correct one — against a live server.

Tests: 10 unit (`admin`/`observation` modules) + 5 integration
(`tests/observatory_api_integration.rs`, real Postgres + real
Mosquitto + real WebSocket client, gated behind
`GENESIS_OBSERVABILITY_INTEGRATION=1`). Docs:
`docs/mechanics/observatory-api.md`.

**Scope note:** the admin auth scheme is a single static bearer token
(a placeholder proving the structural separation, not a real
credential system) and no real admin command handlers exist yet
(those belong to `genesis-cli`'s domain, not duplicated here) — see
the doc's "Not configurable, deliberately" note.

## W4 — Frontend
*(tasks to be detailed when W4 starts)*

- [ ] W4.1 World/regional/individual/cognitive views
- [ ] W4.2 Historical replay UI

## W5 — Historical replay correctness
*(tasks to be detailed when W2/W4 land)*

- [ ] W5.1 Reconstruct observational state without mutating live world

### Checkpoint W5 (= spec done)
- [ ] All 5 of SPEC-web-observatory.md's Success Criteria pass
