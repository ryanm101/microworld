import { Application, Graphics, Text } from "pixi.js";

/**
 * Minimal real PixiJS rendering (W4 first slice): one circle colored by
 * the world's lifecycle state, with the state name as a label. This is
 * deliberately small — a proof that live telemetry data actually
 * reaches a real PixiJS canvas, not a polished world/region/individual
 * view (that's later W4 scope).
 */

const LIFECYCLE_COLORS: Record<string, number> = {
  Running: 0x2ecc71,
  Paused: 0xe67e22,
  Checkpointing: 0xf1c40f,
  Pausing: 0xf1c40f,
  Resuming: 0xf1c40f,
};
const DEFAULT_COLOR = 0x95a5a6;

let app: Application | null = null;

export async function renderWorldIndicator(
  container: HTMLDivElement,
  lifecycle: string,
): Promise<void> {
  if (!app) {
    app = new Application();
    await app.init({ width: 160, height: 160, backgroundAlpha: 0 });
    container.innerHTML = "";
    container.appendChild(app.canvas);
  }
  app.stage.removeChildren();

  const color = LIFECYCLE_COLORS[lifecycle] ?? DEFAULT_COLOR;

  const circle = new Graphics().circle(80, 70, 50).fill(color);
  app.stage.addChild(circle);

  const label = new Text({
    text: lifecycle,
    style: { fontSize: 14, fill: 0x222222 },
  });
  label.anchor.set(0.5);
  label.x = 80;
  label.y = 140;
  app.stage.addChild(label);
}
