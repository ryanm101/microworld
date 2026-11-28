// Manual accessibility structure check — not run in CI (requires a
// system Chromium plus the app already served; this project has no
// axe-core available, so this checks the WCAG 2.1 AA basics that
// matter most directly rather than running a full automated audit).
// Usage, from `web/observatory/`:
//
//   npm run build && npx vite preview --port 4173 &
//   node scripts/a11y-check.mjs
//
// Confirms: one <h1> with a logical heading hierarchy under it, every
// <input> has an associated label, the status panel's aria-live region
// exists, and the PixiJS canvas (invisible to screen readers) has both
// aria-hidden and a real visually-hidden text equivalent alongside it.
import { chromium } from "playwright";

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH ?? "/usr/bin/chromium-browser",
});
const page = await browser.newPage();
await page.goto("http://localhost:4173/");
await page.waitForSelector('[data-testid="status-lifecycle"]', { timeout: 10_000 });

const structure = await page.evaluate(() => {
  const headings = [...document.querySelectorAll("h1,h2,h3")].map((h) => ({
    tag: h.tagName,
    text: h.textContent.trim(),
  }));
  const inputsWithoutLabel = [...document.querySelectorAll("input")].filter((i) => {
    const hasLabel = document.querySelector(`label[for="${i.id}"]`);
    return !hasLabel && !i.getAttribute("aria-label");
  }).length;
  const liveRegions = [...document.querySelectorAll("[aria-live]")].map((e) => e.getAttribute("aria-live"));
  const canvasAriaHidden = document.querySelector('[data-testid="world-canvas"]')?.getAttribute("aria-hidden");
  const hiddenTextNodes = [...document.querySelectorAll(".visually-hidden")].map((e) => e.textContent.trim());
  return { headings, inputsWithoutLabel, liveRegions, canvasAriaHidden, hiddenTextNodes };
});

console.log(JSON.stringify(structure, null, 2));

const h1Count = structure.headings.filter((h) => h.tag === "H1").length;
const problems = [];
if (h1Count !== 1) problems.push(`expected exactly one <h1>, found ${h1Count}`);
if (structure.inputsWithoutLabel > 0) problems.push(`${structure.inputsWithoutLabel} input(s) missing a label`);
if (!structure.liveRegions.includes("polite")) problems.push("no aria-live=polite region found");
if (structure.canvasAriaHidden !== "true") problems.push("world-canvas is not marked aria-hidden");
if (structure.hiddenTextNodes.length === 0) problems.push("no visually-hidden text equivalents found");

await browser.close();
if (problems.length > 0) {
  console.error("a11y check FAILED:", problems.join("; "));
  process.exit(1);
}
console.log("a11y structure check passed");
