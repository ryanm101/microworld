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

**Hardening pass (`api-and-interface-design` skill):** found and fixed
three real gaps. (1) Error responses were three different shapes
across observation/replay/admin (plain text, empty body, and a
misreported field name) — unified into one `error.rs` module, one
`{"error": {"code", "message"}}` shape everywhere. (2) Clock-history
had no way to page past the first `limit` rows — added keyset
pagination (`before_id`/`next_cursor`). (3) Verified naming
consistency (`snake_case` throughout, documented as the deliberate
choice over `camelCase`). Also found and fixed a real test-isolation
bug the new pagination test exposed: `unique_world_id()`'s
millisecond-bucket alone could collide between concurrently-run tests
— same bug class as the earlier MQTT client-id collision, fixed the
same way (atomic counter).

## W4 — Frontend

#### Task W4.1: First real slice — `web/observatory` (Svelte 5 + TS + Vite + PixiJS) — **DONE (first slice)**
**Description:** Minimal real page: fetches `GET /worlds/:id/status`
from a running `observatory-api` (polled every 2s) and renders the
lifecycle state as text plus a real PixiJS canvas (circle colored by
state, labeled). API base URL / world id via `VITE_API_BASE_URL`/
`VITE_WORLD_ID` env vars, not hardcoded.
**What this is not yet:** the full world/regional/individual/cognitive
view set from SPEC-web-observatory.md §34 — one data point, one page.
**Real bug found and fixed along the way:** `observatory-api` had no
CORS headers, so a browser-served frontend on a different origin/port
couldn't read responses at all (confirmed via browser console error,
not assumed) — fixed with a permissive GET-only `CorsLayer` applied in
`build_app` (doesn't weaken the admin router's auth boundary — CORS is
a browser-enforced read permission, not a security mechanism a
non-browser client is bound by).
**Verified for real, not just "it builds":** real Postgres row seeded,
real `observatory-api` run against it, real `vite preview` build served,
loaded in a real headless Chromium (`playwright` + system
`chromium-browser`) via `scripts/visual-smoke-test.mjs`. Confirmed:
rendered DOM text reads "Lifecycle: Running", a real `<canvas>` element
exists (PixiJS actually initialized and drew), screenshot saved for
inspection.
**Verification:** `npm run build` (0 errors), `npm run check` (`svelte-check`,
0 errors/warnings across 821 files), `node scripts/visual-smoke-test.mjs`
against a live stack.
**Files:** `web/observatory/**` (new), `applications/observatory-api/src/lib.rs`
(CORS layer), `applications/observatory-api/Cargo.toml` (`tower-http` dep)
**Estimated scope:** M (first slice)

#### Task W4.1b: Hardened against `frontend-ui-engineering` checklist — **DONE**
**Description:** Replaced the default Vite/Svelte scaffold CSS (purple
"AI aesthetic" marketing template) with a real dark, data-dense design
system (spacing scale, semantic color tokens, type hierarchy). Split
`App.svelte` into `StatusPanel`/`ClockHistoryPanel`/`WorldCanvas`
components (data fetching separated from presentation). Added real
loading/error/empty states for every data source. Added a typed,
shape-validated API client (`lib/api.ts`/`lib/types.ts` — third-party
responses checked before use, not trusted). Added real keyboard-
accessible interactive elements (world ID selector, refresh button),
one `<h1>` with logical heading nesting, an `aria-live="polite"` status
region, and an `aria-hidden` + visually-hidden text equivalent for the
PixiJS canvas (invisible to screen readers by default). Added a basic
clock-history view using already-exposed API data — this is the start
of W4.2's "world view," not the full regional/individual/cognitive set
(individual-level view still blocked on `observatory-api` not exposing
individual data yet).
**Verified for real:** `scripts/responsive-check.mjs` (320/768/1024/
1440px — no horizontal overflow, zero console errors at any width,
screenshots saved) and `scripts/a11y-check.mjs` (exactly one `<h1>`,
zero unlabeled inputs, `aria-live=polite` present, canvas `aria-hidden`
confirmed, visually-hidden text equivalents present) against a real
running stack via headless Chromium. `npm run check`/`npm run build`
both 0 errors/warnings.
**Deviation handled:** the clock-history API response shape changed
concurrently under this work (a parallel `observatory-api` hardening
pass added cursor pagination: `{data, next_cursor}` instead of a bare
array) — adapted the frontend to the new real shape rather than
reverting it.
**Files:** `web/observatory/src/{App.svelte,app.css,lib/*,components/*}`,
`web/observatory/scripts/{a11y-check,responsive-check}.mjs`
**Estimated scope:** M

#### Task W4.2: World/regional/individual/cognitive views — **DONE (individual view)**
**Description:** Added `GET /worlds/:id/replay/:region_id/:tick/individuals/:individual_id`
(`applications/observatory-api/src/replay.rs`) exposing full per-
individual detail (vitals, traits, brain architecture, genealogy)
straight from the same checkpoint files W5.1 already reads read-only —
no new telemetry plumbing needed, the data was already captured by
Phase B's checkpoint schema. `replay::find_individual` is a pure,
directly unit-tested lookup (match + not-found cases, including
genealogy presence/absence).
**Acceptance criteria:**
- [x] Requesting an unknown individual at a valid tick/region returns a
      clean 404 in the standard error shape, not a panic
- [x] Reading individual detail never mutates the source checkpoint
      file (same non-mutation proof pattern as W5.1's snapshot endpoint)
**Verification:** `cargo test -p observatory-api --lib` (5 new
`find_individual` tests) + a real container-backed integration test
(`individual_detail_returns_real_data_and_404s_for_an_unknown_individual_without_mutating_the_checkpoint`),
run 3x consecutively under both `--test-threads=1` and default
parallelism, clean each time.
**Files:** `applications/observatory-api/src/replay.rs` (extended),
`docs/mechanics/historical-replay.md`
**Remaining gap:** no "cognitive view" showing brain internals (Q-table
contents, neural weights) — `brain_architecture` (the tag) is exposed,
not the learned parameters themselves. Not attempted; would need a
dedicated endpoint and is lower-value than the rest of this pass.

#### Task W4.3: Historical replay UI (consumes W5's replay endpoint) — **DONE**
**Description:** `ReplayPanel.svelte` (region/tick form → population
table) + `IndividualDetailPanel.svelte` (full vitals/traits/brain/
genealogy for a selected individual), following the exact component/
design-system conventions the `frontend-ui-engineering` hardening pass
established (`lib/api.ts`/`lib/types.ts` typed + shape-validated
fetches, real loading/error/empty states, keyboard-accessible
selection via real `<button>` elements, `aria-live` regions).
**Acceptance criteria:**
- [x] Renders real data from a real running stack, not a mock
- [x] Keyboard accessible, correct heading hierarchy, labeled inputs
- [x] No horizontal overflow or console errors at 320/768/1024/1440px
**Verification:** A new `applications/observatory-api/examples/seed_checkpoint.rs`
dev utility writes a real, valid checkpoint (a founder + a descendant
with real genealogy and a different brain architecture) so manual/
browser verification has real data to render without needing a full
simulation run. `scripts/visual-smoke-test.mjs` (extended, not
duplicated into a fourth script) drove a real Chromium against the
real stack: 2 population rows rendered, selecting the descendant
fetched and rendered its real detail (brain architecture `"Linear"`,
parents `1 & 1`, generation `1`). `scripts/responsive-check.mjs` and
`scripts/a11y-check.mjs` both still pass with the new panels present
(one `<h1>`, zero unlabeled inputs, 3 `aria-live="polite"` regions, no
overflow/console errors at any of the four breakpoints).
**Files:** `web/observatory/src/components/{ReplayPanel,IndividualDetailPanel}.svelte`
(new), `web/observatory/src/lib/{api.ts,types.ts}` (extended),
`web/observatory/src/App.svelte` (extended),
`applications/observatory-api/examples/seed_checkpoint.rs` (new)

## W5 — Historical replay correctness — **DONE**

#### Task W5.1: Read-only checkpoint replay — **DONE**
**Description:** `persistence::load_checkpoint_readonly` reads and
decodes a checkpoint file via `std::fs::read` only (no write path
anywhere in the function) — the correctness property historical replay
depends on. Exposed via `GET /worlds/:id/replay/:region_id/:tick` on
`observatory-api`, reading from an operator-configured
`GENESIS_CHECKPOINT_DIR` (no archive-upload pipeline exists yet — see
`docs/mechanics/historical-replay.md`'s scope-limit note).
**Acceptance criteria:**
- [x] Replaying a checkpoint file never mutates its bytes or mtime
      (proven: 5 repeated reads, byte-for-byte + mtime comparison)
- [x] Replaying a frozen snapshot has zero effect on a concurrently
      "live" (separately advancing) checkpoint file
- [x] A corrupted checkpoint fails cleanly via the existing checksum
      check, not a panic
- [x] Path construction only ever substitutes parsed `u64` integers —
      a traversal-shaped request segment is rejected at parse time,
      never reaches the filesystem
**Verification:** `cargo test -p persistence --lib replay` (6/6),
`cargo test -p observatory-api --lib replay` (3/3), plus a real
container-backed integration test (`replay_reconstructs_a_real_checkpoint_without_mutating_it_on_disk`)
writing a real `IndividualRecord`-populated checkpoint, replaying it
over real HTTP, and asserting the on-disk bytes are unchanged
afterward — run 3x consecutively, clean each time.
**Files:** `crates/persistence/src/replay.rs` (new),
`applications/observatory-api/src/replay.rs` (new),
`docs/mechanics/historical-replay.md`

### Checkpoint W5 (= spec done)
- [x] All 5 of SPEC-web-observatory.md's Success Criteria addressed,
      4 of 5 a clean pass, 1 genuinely gated on separate future work:
  1. Browser renders live telemetry — **pass**: world status, clock
     history, replay population list, full individual detail
     (vitals/traits/brain architecture/genealogy), and now a
     cognitive view showing real learned brain internals (Q-table
     entries for Tabular, output-layer weight magnitude for the
     neural architectures, honestly empty for Random) all render from
     real data (W4.1–W4.3, cognitive view closed 2026-11-29).
  2. Dead individuals remain inspectable via historical archive —
     **mechanism proven** (replay's `IndividualDetail`/`IndividualSummary`
     both correctly expose `alive: false` individuals, and the frontend
     renders a dead individual's full detail identically to a live
     one's) but **still gated** on an archive-upload pipeline that
     doesn't exist yet — only just-produced local checkpoints in
     `GENESIS_CHECKPOINT_DIR` are reachable, not a long-term historical
     archive. This is the one remaining real gap in the spec.
  3. Historical replay reconstructs state without mutating the live
     world — **pass**, proven (W5.1, W4.2)
  4. Observatory failure doesn't stop simulation — **pass** (unchanged
     from W1/W3 — telemetry/API failure was already structurally unable
     to affect `region-node`'s tick progression)
  5. Admin requires auth, observation doesn't — **pass** (W3.3)
