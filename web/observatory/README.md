# Genesis Observatory (frontend)

The real frontend for `specs/SPEC-web-observatory.md`: Svelte 5 +
TypeScript, four tabs, all reading from a running `observatory-api`
(see the repo root's [docs/ARCHITECTURE.md](../../docs/ARCHITECTURE.md#observability-stack)
for the full endpoint list).

- **Live** — polls the running cluster: a canvas World Map (every
  region's real procedurally-generated terrain, individuals as dots,
  pan/zoom/click-to-inspect), world status, and recent tick history.
- **Historic** — queries persisted replay snapshots directly, so it
  works even if the simulation cluster isn't currently up. Stops Live's
  polling loop while active.
- **News** — a narrated feed of real chronicle events (deaths,
  elections, migrations, tool-assisted hunts, group migration events,
  ...).
- **KPIs** — per-region survival/learning/leadership/migration counts,
  derived entirely from the same `/map` + `/chronicle/*` data the other
  tabs already read — no separate measurement pipeline.

## Running

```sh
cp .env.example .env   # set VITE_API_BASE_URL / VITE_WORLD_ID if needed
npm install
npm run dev
```

Requires a running `observatory-api` (see the repo root's
`deployments/observability/` and `make observability-up`) with CORS
enabled (already wired in `build_app` — any origin, GET only, read-only
routes only).

## Verifying it actually renders

```sh
npm run check    # svelte-check + tsc, no emit
npm run build && npx vite preview   # production build smoke test
```

`scripts/` has several manual (not CI) smoke tests that drive a real
headless Chromium against the running dev/preview server and save a
screenshot: `visual-smoke-test.mjs` (page loads, core elements present),
`terrain-smoke-test.mjs` (World Map renders real terrain, not empty
boxes), `a11y-check.mjs`, and `responsive-check.mjs`.
