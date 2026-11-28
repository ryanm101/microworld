// Manual visual smoke test for the W4 frontend slice — not run in CI
// (requires a system Chromium plus a real observatory-api + Postgres +
// Mosquitto running). Usage, from `web/observatory/`:
//
//   make -C ../.. observability-up
//   (cargo run -p observatory-api &)
//   npm run build && npx vite preview --port 4173 &
//   node scripts/visual-smoke-test.mjs
//
// Confirms real data fetched from a real running API renders into the
// DOM and into an actual PixiJS canvas (not just that the build
// succeeds). Saves a screenshot for human inspection.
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

await browser.close();
