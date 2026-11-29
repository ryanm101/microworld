# Implementation Plan: Genesis — Web Observatory

Covers `SPEC-web-observatory.md` only. Depends on Phase A
(`SPEC-infrastructure.md`) and Phase B (`SPEC-survival-learning.md`),
both complete. Does not touch `crates/consensus`, `crates/world-clock`,
or any simulation crate's mutable state — read-only by construction.

## Overview

Give external, read-only visibility into the running world: telemetry
over MQTT, a collector archiving to Postgres, an Axum REST+WebSocket
API, a Svelte/PixiJS frontend, and a separately authenticated admin
interface. The observatory must never be able to influence the
simulation and must never be required for it to run.

## Capability map

This spec bundles independently testable capabilities with different
consumers (per its own Open Questions) — treated as a map, not one
monolithic build:

| id | responsibility | depends on |
|---|---|---|
| telemetry | wire types, topics, `TelemetrySink` trait | — |
| collector | subscribe, archive to Postgres + binary archive | telemetry |
| observatory-api | Axum REST+WebSocket, admin router | collector |
| frontend | Svelte/PixiJS rendering | observatory-api |
| replay | historical reconstruction from snapshots | collector |

Build order: telemetry → collector → observatory-api → {frontend, replay}

## Environment reality check (done before any task below)

Checked this machine: **no `mosquitto`, no `psql`/`pg_isready` installed.**
Per this project's standing rule (same as the ESP32 toolchain earlier),
installing new system services requires explicit human approval first —
not done here. Documented in `docs/decisions/web-observatory-stack.md`.
Consequence: `collector`/`observatory-api` tasks below are blocked on
that approval for their *real* broker/DB integration; the parts that
don't need a live broker/DB (data model, topic/schema design, in-memory
test doubles proving the design) are not blocked and come first.

## Architecture decisions

- `TelemetrySink` trait lives in `crates/telemetry`, mirrors this
  project's `Transport`/`Storage` pattern (`platform-api`).
- Read-only boundary enforced at the dependency level, not just by
  convention: `crates/telemetry`, `applications/collector`, and
  `applications/observatory-api` must never depend on `crates/consensus`
  or any crate that can construct a `ManagementCommand` — verified by
  `cargo tree` / Cargo.toml inspection as part of each task's
  verification, not just code review.
- Wire format: `serde` + `postcard`, consistent with the rest of the
  project — telemetry is a new message family, not reuse of
  `protocol::Envelope` (that's the P2P consensus/transport wire format;
  telemetry is a distinct, lower-stakes, loss-tolerant channel).

## Task List

### W1 — Telemetry foundation (crates/telemetry)
- [ ] W1.1 Topic structure + `TelemetryMessage` wire types (WorldStatus,
      WorldClock first; Region*/Individual*/History* follow once a
      collector exists to consume them meaningfully)
- [ ] W1.2 `TelemetrySink` trait + bounded in-memory test double
- [ ] W1.3 Minimal emission hook in `applications/region-node`

**Checkpoint W1:** telemetry types round-trip via postcard; oversized/
malformed payloads are rejected before publish, not silently sent;
`crates/telemetry` has zero dependency on `crates/consensus` (verified).

### W2 — Collector (blocked on Postgres approval for the real sink)
- [ ] W2.1 Postgres schema design (`docs/schemas/`) — no DB needed to
      design and document this
- [ ] W2.2 Collector subscribe+archive logic against an in-memory
      broker/DB test double (proves correctness without needing
      Mosquitto/Postgres installed)
- [ ] W2.3 Real Mosquitto+Postgres wiring — **blocked**, needs approval

### W3 — Observatory API — **done**
- [x] W3.1 Axum REST read endpoints over the collector's archive
- [x] W3.2 WebSocket live telemetry relay
- [x] W3.3 Separately authenticated admin router shell — real auth
      boundary proven live (route_layer applied pre-merge, `AdminState`
      holds no DB/MQTT handle); real pause/resume/etc. handlers remain
      `genesis-cli`'s domain, not duplicated here. See
      `tasks/todo-web-observatory.md` and `docs/mechanics/observatory-api.md`
      for full detail.

**Checkpoint W3 (done):** 10 unit + 5 real-container-backed integration
tests passing. Human review pending before starting W4.

### W4 — Frontend (Svelte 5 + TS + Vite + PixiJS)
- [x] W4.1 First real slice (done): one page, real fetch, real PixiJS
      render, verified in a real headless browser against a real
      running stack — not just "it builds". Found and fixed a real
      CORS gap in `observatory-api` along the way.
- [x] W4.2 World/regional/individual/cognitive views — **fully done**.
      `StatusPanel`, `ClockHistoryPanel`, `ReplayPanel`'s per-tick
      population list, `IndividualDetailPanel`, and now
      `CognitiveView.svelte`: a new `.../cognitive` endpoint decodes
      each architecture's real learned state (Q-table for Tabular,
      output-layer weight magnitude for Linear/FeedForward/Recurrent,
      honestly empty for Random — never fabricated) via each brain
      crate's own `summarize()`, verified end-to-end against a
      genuinely trained brain through a real checkpoint file and real
      HTTP request (2026-11-29).
- [x] W4.3 Historical replay UI done — `ReplayPanel.svelte` (region/
      tick form → population table) + `IndividualDetailPanel.svelte`
      (vitals/traits/brain/genealogy for a selected individual),
      consuming W5's replay endpoint. This checkbox was stale (code
      landed, tracking wasn't updated to match) — corrected 2026-11-29.

### W5 — Historical replay correctness — done
- [x] W5.1 Read-only checkpoint replay: `persistence::load_checkpoint_readonly`
      (read-only by construction, non-mutation proven under both
      repeated-read and concurrent-live-progression scenarios) + a new
      `GET /worlds/:id/replay/:region_id/:tick` endpoint on
      `observatory-api`, path-traversal-safe by parsing ids as `u64`
      before any path is built. Scope limit, documented: reads from an
      operator-configured local directory — no archive-upload pipeline
      exists yet to get *historical* (as opposed to just-produced)
      checkpoints into it.

**Checkpoint W5 (= spec done, 2026-11-29):** SPEC-web-observatory.md's
5 Success Criteria: 4 pass outright (full view set including the
cognitive view, replay non-mutation, observatory failure doesn't stop
simulation, admin auth separation). 1 remains genuinely gated on
separate future work: dead individuals inspectable via replay is
mechanism-proven but requires an archival pipeline (shipping
checkpoints into a long-term store) that doesn't exist yet — only
just-produced local checkpoints are reachable today. W4.2 and W4.3 are
both now done; the only thing not attempted in this spec is that
archival pipeline itself.

## Risks

| Risk | Mitigation |
|---|---|
| Building against test doubles diverges from real Mosquitto/Postgres behavior | Keep the trait boundary (`TelemetrySink`, a future `ArchiveStore`) thin and test the real integrations the moment approval/install happens, don't let test-double behavior become assumed truth |
| Frontend stack (Svelte/PixiJS) has no established convention in this Rust-heavy project yet | First frontend task should be minimal scaffolding + one real rendered view, not a big-bang build |

## Open Questions

- Exact Postgres schema normalization — draft in W2.1, revise once
  collector's real write patterns are known.
- Whether `web/observatory` needs its own package manager setup
  (npm/pnpm) decided when W4 starts — not needed for W1-W3.
