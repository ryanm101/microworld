# Genesis Observatory (W4 — frontend)

A minimal, real first slice of SPEC-web-observatory.md's frontend:
fetches `/worlds/:id/status` from a running `observatory-api` and
renders the lifecycle state as text plus a small PixiJS canvas (a
colored circle, labeled with the state). Polls every 2 seconds.

This is deliberately small — one page, one data point — not the full
world/regional/individual/cognitive view set from the spec. See
`tasks/todo-web-observatory.md` (W4) for what's left.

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

`npm run build && npx vite preview` serves the production build.
`scripts/visual-smoke-test.mjs` is a manual (not CI) smoke test that
loads the page in a real headless Chromium, confirms the lifecycle text
and a real `<canvas>` element are present, and saves a screenshot.
