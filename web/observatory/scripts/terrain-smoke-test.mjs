// Manual visual smoke test for the 3D terrain + "ant farm" individual
// positioning slice. Not run in CI (requires a real observatory-api
// pointed at seeded checkpoints). Usage, from `web/observatory/`:
//
//   cargo run -p observatory-api --example seed_checkpoint -- /tmp/ckpt 1 0 100 6
//   GENESIS_CHECKPOINT_DIR=/tmp/ckpt GENESIS_OBSERVATORY_BIND=127.0.0.1:8099 \
//     target/release/observatory-api &
//   VITE_API_BASE_URL=http://localhost:8099 VITE_WORLD_ID=1 npx vite --port 4174 &
//   node scripts/terrain-smoke-test.mjs
//
// Confirms the 3D terrain view renders a real WebGL canvas fed by the
// live /terrain endpoint, and that stepping the shared replay tick
// moves individual markers to their real recorded positions.
import { chromium } from "playwright";

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH ?? "/usr/bin/chromium-browser",
});
const page = await browser.newPage({ viewport: { width: 1280, height: 1400 } });
page.on("pageerror", (err) => console.error("PAGE ERROR:", err));
page.on("console", (msg) => {
  if (msg.type() === "error") console.error("CONSOLE ERROR:", msg.text());
});

await page.goto(process.env.OBSERVATORY_URL ?? "http://localhost:4174/");
await page.waitForSelector('[data-testid="status-lifecycle"]', { timeout: 10_000 });

// Load the seeded replay snapshot: region 0, tick 100.
await page.fill("#replay-region-input", "0");
await page.fill("#replay-tick-input", "100");
await page.click('form:has(#replay-region-input) button[type="submit"]');
await page.waitForSelector('[data-testid="replay-population-table"]', { timeout: 10_000 });

const rowCount = await page.locator('[data-testid="replay-population-table"] tbody tr').count();
console.log("Replay population rows rendered:", rowCount);
if (rowCount !== 2) {
  throw new Error(`expected 2 seeded individuals, found ${rowCount}`);
}

// Terrain view should pick up the shared region and render a real
// WebGL canvas (not an empty placeholder).
await page.waitForSelector('[data-testid="terrain-canvas"] canvas', { timeout: 10_000 });
const canvasCount = await page.locator('[data-testid="terrain-canvas"] canvas').count();
console.log("Three.js canvas elements found:", canvasCount);
if (canvasCount < 1) {
  throw new Error("expected a real <canvas> element from Three.js, found none");
}

const descriptionBefore = await page.textContent('[data-testid="terrain-canvas"] + p');
console.log("Terrain description (tick 100):", descriptionBefore);
if (!descriptionBefore.includes("2 individual(s) plotted")) {
  throw new Error(`expected both individuals plotted at tick 100, got: ${descriptionBefore}`);
}

await page.locator('[data-testid="terrain-canvas"]').scrollIntoViewIfNeeded();
await page.waitForTimeout(300);
await page.screenshot({ path: "terrain-smoke-screenshot-tick100.png" });
console.log("Screenshot saved to terrain-smoke-screenshot-tick100.png");

// Step the shared tick forward via the terrain view's own controls —
// this should also move the markers to the individuals' tick-105
// positions, and the other panels (replay table) should follow since
// `tick` is a bindable prop shared across the whole app.
for (let i = 0; i < 5; i++) {
  await page.click('.tick-controls button:has-text("Next tick")');
}
await page.waitForFunction(
  () => document.querySelector('[data-testid="terrain-canvas"] + p')?.textContent?.includes("region 0"),
  { timeout: 10_000 },
);
// Give the async refetch triggered by the tick change a moment to resolve.
await page.waitForTimeout(500);

const tickLabel = await page.textContent(".tick-controls .mono");
console.log("Tick label after stepping:", tickLabel);
if (!tickLabel.includes("105")) {
  throw new Error(`expected tick to have advanced to 105, got: ${tickLabel}`);
}

const descriptionAfter = await page.textContent('[data-testid="terrain-canvas"] + p');
console.log("Terrain description (tick 105):", descriptionAfter);
if (!descriptionAfter.includes("2 individual(s) plotted")) {
  throw new Error(`expected both individuals still plotted at tick 105, got: ${descriptionAfter}`);
}

await page.screenshot({ path: "terrain-smoke-screenshot-tick105.png" });
console.log("Screenshot saved to terrain-smoke-screenshot-tick105.png");

await page.screenshot({ path: "terrain-smoke-screenshot-closeup.png", clip: { x: 427, y: 170, width: 420, height: 420 } });
console.log("Closeup screenshot saved to terrain-smoke-screenshot-closeup.png");

await browser.close();
