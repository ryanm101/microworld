// Manual responsive-layout check — not run in CI (requires a system
// Chromium plus the app already served). Usage, from `web/observatory/`:
//
//   npm run build && npx vite preview --port 4173 &
//   node scripts/responsive-check.mjs
//
// Confirms no horizontal overflow and no console errors at each of the
// four breakpoints this project tests against (320/768/1024/1440px),
// per the frontend-ui-engineering verification checklist. Screenshots
// saved under scripts/ for human inspection (gitignored).
import { chromium } from "playwright";

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH ?? "/usr/bin/chromium-browser",
});

let anyFailed = false;
for (const width of [320, 768, 1024, 1440]) {
  const page = await browser.newPage({ viewport: { width, height: 800 } });
  const consoleErrors = [];
  page.on("pageerror", (err) => consoleErrors.push(String(err)));
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });

  await page.goto("http://localhost:4173/");
  await page.waitForSelector('[data-testid="status-lifecycle"]', { timeout: 10_000 });

  const hasHorizontalOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth > document.documentElement.clientWidth,
  );

  console.log(`width=${width}px overflow=${hasHorizontalOverflow} consoleErrors=${consoleErrors.length}`);
  if (hasHorizontalOverflow || consoleErrors.length > 0) {
    anyFailed = true;
    for (const e of consoleErrors) console.error(`  [${width}px]`, e);
  }

  await page.screenshot({ path: `scripts/responsive-${width}.png` });
  await page.close();
}

await browser.close();
if (anyFailed) {
  console.error("responsive check FAILED — see above");
  process.exit(1);
}
console.log("responsive check passed at all four breakpoints");
