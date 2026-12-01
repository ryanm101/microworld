<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { fetchTerrain, fetchWorldMap } from '../lib/api';
  import type { ApiResult, RegionMapSummary, TerrainGrid, WorldMap } from '../lib/types';

  let { apiBase, worldId }: { apiBase: string; worldId: string } = $props();

  // Same palette as TerrainView.svelte (kept in sync with
  // crates/geography's `Terrain` enum via that component's own comment)
  // — duplicated rather than shared because one is Three.js hex numbers
  // and this is Canvas2D CSS color strings.
  const TERRAIN_COLORS: Record<string, string> = {
    DeepOcean: '#0a3d62',
    ShallowWater: '#1e6091',
    Coast: '#d8c9a3',
    Wetland: '#4a6b3a',
    Grassland: '#6fa83a',
    Forest: '#2f5d32',
    Desert: '#d9b36c',
    Highland: '#8a7a5c',
    Mountain: '#8c8c8c',
    Ice: '#e8f4f8',
  };
  const UNKNOWN_TERRAIN_COLOR = '#ff00ff';
  const REGION_SIZE = 64;
  // Matches TerrainView's own default — this deployment only ever runs
  // one world seed, so there's no per-region seed selection here.
  const TERRAIN_SEED = 1;
  const POLL_INTERVAL_MS = 2000;
  const MIN_ZOOM = 1;
  const MAX_ZOOM = 8;
  const DRAG_THRESHOLD_PX = 3;

  let canvasEl = $state<HTMLCanvasElement | null>(null);
  let mapResult = $state<ApiResult<WorldMap>>({ status: 'loading' });
  let selectedRegionId = $state<number | null>(null);
  let zoom = $state(1);
  let offsetX = $state(0);
  let offsetY = $state(0);

  // Not `$state`: mutated imperatively and redrawn via explicit draw()
  // calls, the same way `zoom`/`offsetX`/`offsetY` are — a canvas has no
  // declarative DOM for Svelte to diff against, so there's nothing for
  // fine-grained reactivity on this map to buy us.
  const terrainCache = new Map<number, TerrainGrid>();
  // Regions whose most recent terrain fetch failed — drawn distinctly from
  // "still loading" so a persistently-failing region doesn't look identical
  // to one that's simply mid-fetch (both used to render as the same
  // near-black fill, indistinguishable from each other or from the canvas
  // background).
  const terrainFailed = new Set<number>();

  let dragging = false;
  let dragMoved = false;
  let dragStart = { x: 0, y: 0 };
  let pollHandle: ReturnType<typeof setInterval> | undefined;

  let selectedRegion = $derived(
    mapResult.status === 'ok'
      ? (mapResult.data.regions.find((r) => r.region_id === selectedRegionId) ?? null)
      : null,
  );

  function worldBounds(regions: RegionMapSummary[]) {
    if (regions.length === 0) {
      return { minX: 0, minY: 0, maxX: REGION_SIZE, maxY: REGION_SIZE };
    }
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const region of regions) {
      minX = Math.min(minX, region.origin.x);
      minY = Math.min(minY, region.origin.y);
      maxX = Math.max(maxX, region.origin.x + REGION_SIZE);
      maxY = Math.max(maxY, region.origin.y + REGION_SIZE);
    }
    return { minX, minY, maxX, maxY };
  }

  /** Shared by draw() and regionAtPoint() so hit-testing can never drift
   * out of sync with what's actually rendered. */
  function computeTransform(regions: RegionMapSummary[], canvasWidth: number, canvasHeight: number) {
    const bounds = worldBounds(regions);
    const worldWidth = bounds.maxX - bounds.minX;
    const worldHeight = bounds.maxY - bounds.minY;
    const fitScale = Math.min(canvasWidth / worldWidth, canvasHeight / worldHeight);
    const scale = fitScale * zoom;
    const originX = canvasWidth / 2 - (bounds.minX + worldWidth / 2) * scale + offsetX;
    const originY = canvasHeight / 2 - (bounds.minY + worldHeight / 2) * scale + offsetY;
    return { scale, originX, originY };
  }

  async function ensureTerrainLoaded(regionIds: number[]) {
    const missing = regionIds.filter((id) => !terrainCache.has(id));
    if (missing.length === 0) {
      return;
    }
    const loaded = await Promise.all(
      missing.map(async (id) => [id, await fetchTerrain(apiBase, worldId, String(id), TERRAIN_SEED)] as const),
    );
    for (const [id, result] of loaded) {
      if (result.status === 'ok') {
        terrainCache.set(id, result.data);
        terrainFailed.delete(id);
      } else {
        terrainFailed.add(id);
        console.warn(`world map: terrain fetch failed for region ${id}:`, result);
      }
    }
    draw();
  }

  async function poll() {
    const result = await fetchWorldMap(apiBase, worldId);
    mapResult = result;
    if (result.status === 'ok') {
      await ensureTerrainLoaded(result.data.regions.map((r) => r.region_id));
    }
    draw();
  }

  function draw() {
    if (!canvasEl || mapResult.status !== 'ok') {
      return;
    }
    const ctx = canvasEl.getContext('2d');
    if (!ctx) {
      return;
    }
    const { width, height } = canvasEl;
    ctx.fillStyle = '#05080f';
    ctx.fillRect(0, 0, width, height);

    const regions = mapResult.data.regions;
    const { scale, originX, originY } = computeTransform(regions, width, height);

    ctx.save();
    ctx.translate(originX, originY);
    ctx.scale(scale, scale);

    for (const region of regions) {
      const terrain = terrainCache.get(region.region_id);
      if (terrain) {
        // tile.x/tile.y are already absolute world coordinates (see
        // crates/geography's Tile::position, origin + local offset) — the
        // backend never sends region-local coordinates, so adding
        // region.origin here would double-offset every tile into the
        // wrong cell.
        for (const tile of terrain.tiles) {
          ctx.fillStyle = TERRAIN_COLORS[tile.terrain] ?? UNKNOWN_TERRAIN_COLOR;
          ctx.fillRect(tile.x, tile.y, 1, 1);
        }
      } else {
        ctx.fillStyle = terrainFailed.has(region.region_id) ? '#3a1f24' : '#262b38';
        ctx.fillRect(region.origin.x, region.origin.y, REGION_SIZE, REGION_SIZE);
      }

      ctx.strokeStyle = region.region_id === selectedRegionId ? '#ffd166' : 'rgba(255, 255, 255, 0.25)';
      ctx.lineWidth = (region.region_id === selectedRegionId ? 2 : 1) / scale;
      ctx.strokeRect(region.origin.x, region.origin.y, REGION_SIZE, REGION_SIZE);

      for (const individual of region.individuals) {
        ctx.beginPath();
        const dotRadius = Math.max(0.6, 1.4 / Math.sqrt(scale));
        ctx.fillStyle = individual.alive ? '#5ee07a' : '#e05e5e';
        ctx.arc(individual.position.x, individual.position.y, dotRadius, 0, Math.PI * 2);
        ctx.fill();
      }
    }
    ctx.restore();
  }

  function regionAtPoint(clientX: number, clientY: number): number | null {
    if (!canvasEl || mapResult.status !== 'ok') {
      return null;
    }
    const rect = canvasEl.getBoundingClientRect();
    const px = (clientX - rect.left) * (canvasEl.width / rect.width);
    const py = (clientY - rect.top) * (canvasEl.height / rect.height);
    const regions = mapResult.data.regions;
    const { scale, originX, originY } = computeTransform(regions, canvasEl.width, canvasEl.height);
    const worldX = (px - originX) / scale;
    const worldY = (py - originY) / scale;
    const hit = regions.find(
      (region) =>
        worldX >= region.origin.x &&
        worldX < region.origin.x + REGION_SIZE &&
        worldY >= region.origin.y &&
        worldY < region.origin.y + REGION_SIZE,
    );
    return hit?.region_id ?? null;
  }

  function handlePointerDown(event: PointerEvent) {
    dragging = true;
    dragMoved = false;
    dragStart = { x: event.clientX, y: event.clientY };
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  }

  function handlePointerMove(event: PointerEvent) {
    if (!dragging) {
      return;
    }
    const dx = event.clientX - dragStart.x;
    const dy = event.clientY - dragStart.y;
    if (Math.abs(dx) > DRAG_THRESHOLD_PX || Math.abs(dy) > DRAG_THRESHOLD_PX) {
      dragMoved = true;
    }
    offsetX += dx;
    offsetY += dy;
    dragStart = { x: event.clientX, y: event.clientY };
    draw();
  }

  function handlePointerUp(event: PointerEvent) {
    dragging = false;
    if (!dragMoved) {
      selectedRegionId = regionAtPoint(event.clientX, event.clientY);
      draw();
    }
  }

  function handleWheel(event: WheelEvent) {
    event.preventDefault();
    const factor = event.deltaY < 0 ? 1.15 : 1 / 1.15;
    zoom = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom * factor));
    draw();
  }

  function zoomIn() {
    zoom = Math.min(MAX_ZOOM, zoom * 1.3);
    draw();
  }

  function zoomOut() {
    zoom = Math.max(MIN_ZOOM, zoom / 1.3);
    draw();
  }

  function resetView() {
    zoom = 1;
    offsetX = 0;
    offsetY = 0;
    draw();
  }

  function resizeCanvas() {
    if (!canvasEl) {
      return;
    }
    const rect = canvasEl.getBoundingClientRect();
    const ratio = window.devicePixelRatio || 1;
    canvasEl.width = Math.max(1, Math.round(rect.width * ratio));
    canvasEl.height = Math.max(1, Math.round(rect.height * ratio));
    draw();
  }

  onMount(() => {
    resizeCanvas();
    poll();
    pollHandle = setInterval(poll, POLL_INTERVAL_MS);
    window.addEventListener('resize', resizeCanvas);
  });

  onDestroy(() => {
    if (pollHandle) {
      clearInterval(pollHandle);
    }
    if (typeof window !== 'undefined') {
      window.removeEventListener('resize', resizeCanvas);
    }
  });
</script>

<section aria-labelledby="worldmap-heading">
  <h2 id="worldmap-heading">World map</h2>
  <p class="hint">
    Real-time terrain and individuals across every region. Scroll to zoom, drag to pan, click a
    region to inspect it.
  </p>

  <div class="canvas-wrap">
    <canvas
      bind:this={canvasEl}
      data-testid="worldmap-canvas"
      aria-hidden="true"
      onpointerdown={handlePointerDown}
      onpointermove={handlePointerMove}
      onpointerup={handlePointerUp}
      onwheel={handleWheel}
    ></canvas>
    <p class="visually-hidden">
      {#if mapResult.status === 'ok'}
        World map showing {mapResult.data.regions.length} region(s). Use the region list below
        instead of this canvas to inspect individual regions.
      {/if}
    </p>
    {#if mapResult.status === 'loading'}
      <p role="status" class="overlay-message" data-testid="worldmap-loading">Loading world map…</p>
    {:else if mapResult.status === 'error'}
      <p role="alert" class="overlay-message state-error" data-testid="worldmap-error">
        Could not load world map: {mapResult.message}
      </p>
    {:else if mapResult.status === 'empty' || (mapResult.status === 'ok' && mapResult.data.regions.length === 0)}
      <p class="overlay-message" data-testid="worldmap-empty">
        No regions have reported replay data yet.
      </p>
    {/if}
  </div>

  <div class="controls">
    <span class="selection-hint" data-testid="worldmap-selection-hint">
      {selectedRegion ? `Region ${selectedRegion.region_id}` : 'Select a region or individual'}
    </span>
    <button type="button" onclick={zoomOut} aria-label="Zoom out">−</button>
    <button type="button" onclick={zoomIn} aria-label="Zoom in">+</button>
    <button type="button" onclick={resetView}>Reset</button>
  </div>

  {#if selectedRegion}
    <dl class="region-info" data-testid="worldmap-region-info">
      <div>
        <dt>Population</dt>
        <dd class="mono">{selectedRegion.living_count} / {selectedRegion.total_count}</dd>
      </div>
      <div>
        <dt>Region node</dt>
        <dd class="mono">{selectedRegion.region_id}</dd>
      </div>
      <div>
        <dt>Latest tick</dt>
        <dd class="mono">{selectedRegion.latest_tick}</dd>
      </div>
      {#if !terrainCache.has(selectedRegion.region_id)}
        <div>
          <dt>Terrain</dt>
          <dd class={terrainFailed.has(selectedRegion.region_id) ? 'state-error' : ''}>
            {terrainFailed.has(selectedRegion.region_id) ? 'Failed to load, retrying…' : 'Loading…'}
          </dd>
        </div>
      {/if}
    </dl>
  {/if}
</section>

<style>
  section {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius);
    padding: var(--space-4);
  }

  h2 {
    margin-bottom: var(--space-2);
  }

  .hint {
    color: var(--color-text-muted);
    font-size: 0.85rem;
    margin-bottom: var(--space-3);
  }

  .canvas-wrap {
    position: relative;
    width: 100%;
    height: 420px;
    border-radius: var(--radius);
    overflow: hidden;
    background: #05080f;
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
    cursor: grab;
    touch-action: none;
  }

  .overlay-message {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    margin: 0;
    color: var(--color-text-muted);
    pointer-events: none;
  }

  .state-error {
    color: var(--color-status-error);
  }

  .controls {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-3);
  }

  .selection-hint {
    color: var(--color-text-muted);
    font-size: 0.85rem;
    margin-right: auto;
  }

  .region-info {
    display: flex;
    gap: var(--space-6);
    margin-top: var(--space-3);
    padding-top: var(--space-3);
    border-top: 1px solid var(--color-border);
  }

  .region-info dt {
    color: var(--color-text-muted);
    font-size: 0.8rem;
  }

  .region-info dd {
    margin: 0;
  }

  .mono {
    font-family: var(--font-mono);
  }
</style>
