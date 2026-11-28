// Manual visual smoke test for the W4/W4.3 frontend slice — not run in
// CI (requires a system Chromium plus a real observatory-api +
// Postgres + Mosquitto running). Usage, from `web/observatory/`:
//
//   cargo run -p observatory-api --example seed_checkpoint -- /tmp/ckpt 1 1 0
//   make -C ../.. observability-up
//   GENESIS_CHECKPOINT_DIR=/tmp/ckpt (cargo run -p observatory-api --release &)
//   npm run build && npx vite preview --port 4173 &
//   node scripts/visual-smoke-test.mjs
//
// Confirms real data fetched from a real running API renders into the
// DOM and into an actual PixiJS canvas (not just that the build
// succeeds), AND that the replay panel + individual detail view (added
// in the W4.3 pass) render real checkpoint data end to end — the
// seeded checkpoint has two individuals (a founder and a descendant
// with real genealogy/a different brain architecture) so this exercises
// a real, non-trivial fetch-and-render path, not just an empty state.
// Saves screenshots for human inspection.
import { chromium } from "playwright";

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH ?? "/usr/bin/chromium-browser",
});
const page = await browser.newPage();
page.on("pageerror", (err) => console.error("PAGE ERROR:", err));

await page.goto("http://localhost:4173/");
await page.waitForSelector('[data-testid="status-lifecycle"]', { timeout: 10_000 });

const lifecycleText = await page.textContent('[data-testid="status-lifecycle"]');
console.log("Rendered lifecycle text:", lifecycleText);

const canvasCount = await page.locator('[data-testid="world-canvas"] canvas').count();
console.log("PixiJS canvas elements found:", canvasCount);
if (canvasCount < 1) {
  throw new Error("expected a real <canvas> element from PixiJS, found none");
}

await page.screenshot({ path: "smoke-test-screenshot.png" });
console.log("Screenshot saved to smoke-test-screenshot.png");

// Replay panel: default region/tick inputs (1/0) match the checkpoint
// seeded by `seed_checkpoint`. Submitting the form fetches a real
// snapshot from a real checkpoint file on disk.
await page.click('form:has(#replay-region-input) button[type="submit"]');
await page.waitForSelector('[data-testid="replay-population-table"]', { timeout: 10_000 });

const rowCount = await page.locator('[data-testid="replay-population-table"] tbody tr').count();
console.log("Replay population rows rendered:", rowCount);
if (rowCount !== 2) {
  throw new Error(`expected 2 individuals from the seeded checkpoint, found ${rowCount}`);
}

// Select the second individual (id 2, a descendant with real
// genealogy and a different brain architecture than the founder) and
// confirm the detail panel fetches and renders real data, not a
// placeholder.
await page.click('[data-testid="replay-population-table"] tbody tr:nth-child(2) button');
await page.waitForSelector('[data-testid="individual-detail"]', { timeout: 10_000 });

const detailText = (await page.textContent('[data-testid="individual-detail"]')).replace(/\s+/g, " ");
console.log("Individual detail text snippet:", detailText.slice(0, 300));
if (!detailText.includes("Linear")) {
  throw new Error("expected the real brain_architecture ('Linear') to appear in rendered detail");
}

await page.screenshot({ path: "replay-smoke-screenshot.png" });
console.log("Replay screenshot saved to replay-smoke-screenshot.png");

await browser.close();
