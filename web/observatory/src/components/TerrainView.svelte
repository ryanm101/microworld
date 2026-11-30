<script lang="ts">
  import { onDestroy } from 'svelte';
  import * as THREE from 'three';
  import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
  import { fetchReplaySnapshot, fetchTerrain } from '../lib/api';
  import type { ApiResult, IndividualSummary, TerrainGrid } from '../lib/types';

  let {
    apiBase,
    worldId,
    regionId,
    tick = $bindable(null),
  }: {
    apiBase: string;
    worldId: string;
    regionId: string | null;
    tick: string | null;
  } = $props();

  // Terrain type names come from the Rust `Debug` format of `geography::Terrain` —
  // kept in sync with crates/geography's enum variants. Unknown variants render
  // magenta rather than silently guessing a color, so a drifted enum is obvious.
  const TERRAIN_COLORS: Record<string, number> = {
    DeepOcean: 0x0a3d62,
    ShallowWater: 0x1e6091,
    Coast: 0xd8c9a3,
    Wetland: 0x4a6b3a,
    Grassland: 0x6fa83a,
    Forest: 0x2f5d32,
    Desert: 0xd9b36c,
    Highland: 0x8a7a5c,
    Mountain: 0x8c8c8c,
    Ice: 0xe8f4f8,
  };
  const UNKNOWN_TERRAIN_COLOR = 0xff00ff;
  const HEIGHT_SCALE = 24;

  let seedInput = $state('1');
  let activeSeed = $state(1);
  let terrainResult = $state<ApiResult<TerrainGrid>>({ status: 'empty' });
  let population = $state<IndividualSummary[]>([]);

  let containerEl = $state<HTMLDivElement | null>(null);

  let renderer: THREE.WebGLRenderer | null = null;
  let scene: THREE.Scene | null = null;
  let camera: THREE.PerspectiveCamera | null = null;
  let controls: OrbitControls | null = null;
  let animationHandle = 0;
  let terrainMesh: THREE.Mesh | null = null;
  let markerGroup: THREE.Group | null = null;
  let markerGeometry: THREE.SphereGeometry | null = null;
  let aliveMaterial: THREE.MeshStandardMaterial | null = null;
  let deadMaterial: THREE.MeshStandardMaterial | null = null;
  let elevationLookup: Float32Array | null = null;
  let gridSize = 0;
  let regionOrigin: { x: number; y: number } | null = null;

  function colorFor(terrain: string): THREE.Color {
    return new THREE.Color(TERRAIN_COLORS[terrain] ?? UNKNOWN_TERRAIN_COLOR);
  }

  function handleResize() {
    if (!containerEl || !renderer || !camera) return;
    const { clientWidth, clientHeight } = containerEl;
    renderer.setSize(clientWidth, clientHeight);
    camera.aspect = clientWidth / clientHeight;
    camera.updateProjectionMatrix();
  }

  function buildScene() {
    if (!containerEl) return;
    scene = new THREE.Scene();
    scene.background = new THREE.Color(0x14171c);

    camera = new THREE.PerspectiveCamera(
      50,
      containerEl.clientWidth / containerEl.clientHeight,
      0.1,
      1000,
    );
    camera.position.set(0, 55, 85);

    renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setSize(containerEl.clientWidth, containerEl.clientHeight);
    containerEl.appendChild(renderer.domElement);

    controls = new OrbitControls(camera, renderer.domElement);
    controls.target.set(0, 0, 0);
    controls.enableDamping = true;

    scene.add(new THREE.AmbientLight(0xffffff, 0.7));
    const sun = new THREE.DirectionalLight(0xffffff, 0.8);
    sun.position.set(40, 80, 40);
    scene.add(sun);

    markerGeometry = new THREE.SphereGeometry(1.1, 12, 12);
    aliveMaterial = new THREE.MeshStandardMaterial({ color: 0xffd166 });
    deadMaterial = new THREE.MeshStandardMaterial({ color: 0x9b2c2c });

    markerGroup = new THREE.Group();
    scene.add(markerGroup);

    window.addEventListener('resize', handleResize);

    const loop = () => {
      animationHandle = requestAnimationFrame(loop);
      controls?.update();
      if (renderer && scene && camera) renderer.render(scene, camera);
    };
    loop();
  }

  function buildTerrainMesh(grid: TerrainGrid) {
    if (!scene) return;
    if (terrainMesh) {
      scene.remove(terrainMesh);
      terrainMesh.geometry.dispose();
      (terrainMesh.material as THREE.Material).dispose();
      terrainMesh = null;
    }

    const size = grid.size;
    gridSize = size;
    regionOrigin = grid.tiles.length > 0 ? { x: grid.tiles[0].x, y: grid.tiles[0].y } : null;

    const positions = new Float32Array(size * size * 3);
    const colors = new Float32Array(size * size * 3);
    elevationLookup = new Float32Array(size * size);

    // Tiles arrive in local_y-major, local_x-minor order (see
    // observatory-api's terrain_grid_for), so index = localY * size + localX
    // maps directly onto this grid without re-deriving coordinates from x/y.
    for (let localY = 0; localY < size; localY++) {
      for (let localX = 0; localX < size; localX++) {
        const idx = localY * size + localX;
        const tile = grid.tiles[idx];
        const height = tile.elevation * HEIGHT_SCALE;
        elevationLookup[idx] = height;
        const vi = idx * 3;
        positions[vi] = localX - size / 2;
        positions[vi + 1] = height;
        positions[vi + 2] = localY - size / 2;
        const c = colorFor(tile.terrain);
        colors[vi] = c.r;
        colors[vi + 1] = c.g;
        colors[vi + 2] = c.b;
      }
    }

    const indices: number[] = [];
    for (let row = 0; row < size - 1; row++) {
      for (let col = 0; col < size - 1; col++) {
        const a = row * size + col;
        const b = row * size + col + 1;
        const c = (row + 1) * size + col;
        const d = (row + 1) * size + col + 1;
        indices.push(a, c, b, b, c, d);
      }
    }

    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute('position', new THREE.BufferAttribute(positions, 3));
    geometry.setAttribute('color', new THREE.BufferAttribute(colors, 3));
    geometry.setIndex(indices);
    geometry.computeVertexNormals();

    const material = new THREE.MeshStandardMaterial({ vertexColors: true, flatShading: true });
    terrainMesh = new THREE.Mesh(geometry, material);
    scene.add(terrainMesh);
  }

  function updateMarkers() {
    if (!markerGroup || !markerGeometry || !aliveMaterial || !deadMaterial) return;
    markerGroup.clear();
    if (!regionOrigin || !elevationLookup || gridSize === 0) return;

    for (const individual of population) {
      const localX = Math.round(individual.position.x - regionOrigin.x);
      const localY = Math.round(individual.position.y - regionOrigin.y);
      if (localX < 0 || localY < 0 || localX >= gridSize || localY >= gridSize) continue;
      const idx = localY * gridSize + localX;
      const height = elevationLookup[idx] ?? 0;
      const marker = new THREE.Mesh(markerGeometry, individual.alive ? aliveMaterial : deadMaterial);
      marker.position.set(localX - gridSize / 2, height + 1.5, localY - gridSize / 2);
      markerGroup.add(marker);
    }
  }

  async function loadTerrain(region: string, seed: number) {
    terrainResult = { status: 'loading' };
    const result = await fetchTerrain(apiBase, worldId, region, seed);
    terrainResult = result;
    if (result.status === 'ok') {
      buildTerrainMesh(result.data);
      updateMarkers();
    }
  }

  async function loadPopulation(region: string, atTick: string) {
    const result = await fetchReplaySnapshot(apiBase, worldId, region, atTick);
    population = result.status === 'ok' && result.data.population ? result.data.population : [];
    updateMarkers();
  }

  function applySeed(event: SubmitEvent) {
    event.preventDefault();
    activeSeed = Number(seedInput) || 0;
  }

  function stepTick(delta: number) {
    const current = Number(tick ?? '0');
    tick = String(current + delta);
  }

  let terrainDescription = $derived.by(() => {
    if (regionId === null) return 'No region selected yet.';
    if (terrainResult.status !== 'ok') return 'Terrain not loaded yet.';
    const grid = terrainResult.data;
    const aliveCount = population.filter((p) => p.alive).length;
    const populationText =
      population.length === 0
        ? 'No individuals plotted at this tick.'
        : `${population.length} individual(s) plotted (${aliveCount} alive).`;
    return `3D terrain for region ${grid.region_id}, seed ${grid.seed}, ${grid.size} by ${grid.size} tiles. ${populationText}`;
  });

  $effect(() => {
    if (regionId === null) {
      terrainResult = { status: 'empty' };
      return;
    }
    loadTerrain(regionId, activeSeed);
  });

  $effect(() => {
    if (regionId === null || tick === null) {
      population = [];
      updateMarkers();
      return;
    }
    loadPopulation(regionId, tick);
  });

  $effect(() => {
    if (containerEl && !renderer) {
      buildScene();
    }
  });

  onDestroy(() => {
    cancelAnimationFrame(animationHandle);
    window.removeEventListener('resize', handleResize);
    controls?.dispose();
    renderer?.dispose();
    terrainMesh?.geometry.dispose();
    markerGeometry?.dispose();
    aliveMaterial?.dispose();
    deadMaterial?.dispose();
  });
</script>

<section aria-labelledby="terrain-heading">
  <h2 id="terrain-heading">3D terrain</h2>
  <p class="hint">
    Renders the region's procedurally generated terrain as a 3D heightmap. Individuals from the
    replay snapshot loaded above are plotted at their real recorded positions; tick-stepping here
    moves the shared replay tick, so the other panels update too.
  </p>

  <form onsubmit={applySeed}>
    <label for="terrain-seed-input">Terrain seed</label>
    <input id="terrain-seed-input" type="text" inputmode="numeric" bind:value={seedInput} />
    <button type="submit">Reload terrain</button>
  </form>

  {#if regionId !== null}
    <div class="tick-controls">
      <button type="button" onclick={() => stepTick(-1)} disabled={tick === null}>◀ Prev tick</button>
      <span class="mono">{tick === null ? 'no tick loaded' : `tick ${tick}`}</span>
      <button type="button" onclick={() => stepTick(1)} disabled={tick === null}>Next tick ▶</button>
    </div>
  {/if}

  <div aria-live="polite" aria-atomic="true">
    {#if regionId === null}
      <p data-testid="terrain-none-selected">
        Load a replay snapshot above to render its region's terrain.
      </p>
    {:else if terrainResult.status === 'loading'}
      <p role="status" data-testid="terrain-loading">Loading terrain…</p>
    {:else if terrainResult.status === 'error'}
      <p role="alert" class="state-error" data-testid="terrain-error">
        Could not load terrain: {terrainResult.message}
      </p>
    {/if}
  </div>

  <!--
    Canvas pixel content is invisible to assistive technology — the
    visually-hidden paragraph below is the real text equivalent, following
    the same pattern as WorldCanvas.
  -->
  <div bind:this={containerEl} class="terrain-canvas" data-testid="terrain-canvas" aria-hidden="true"></div>
  <p class="visually-hidden">{terrainDescription}</p>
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

  form {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    margin-bottom: var(--space-3);
  }

  form label {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  #terrain-seed-input {
    width: 6rem;
  }

  .tick-controls {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .terrain-canvas {
    width: 100%;
    height: 320px;
    border-radius: var(--radius);
    overflow: hidden;
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
