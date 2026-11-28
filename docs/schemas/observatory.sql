-- Genesis web-observatory historical schema (SPEC-web-observatory.md).
--
-- Scoped to exactly what crates/telemetry defines today (WorldStatus,
-- WorldClock) — not the full eventual scope (regions/individuals/
-- cognition/events). Extend additively as more telemetry types land in
-- follow-up passes; see docs/mechanics/telemetry-collection.md.
--
-- `received_at` is real wall-clock ingestion time, for observability/
-- audit purposes only (e.g. "when did the collector see this"). It is
-- never used to derive or infer simulation time — `authorized_tick` is
-- the only simulation-time value here, carried verbatim from the
-- telemetry message, per this project's "simulation time must never be
-- derived from wall-clock time" rule.

CREATE TABLE IF NOT EXISTS world_status_history (
    id          BIGSERIAL PRIMARY KEY,
    world_id    BIGINT NOT NULL,
    lifecycle   TEXT NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_world_status_world_id_received_at
    ON world_status_history (world_id, received_at DESC);

CREATE TABLE IF NOT EXISTS world_clock_history (
    id              BIGSERIAL PRIMARY KEY,
    world_id        BIGINT NOT NULL,
    authorized_tick BIGINT NOT NULL,
    received_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_world_clock_world_id_received_at
    ON world_clock_history (world_id, received_at DESC);
