<script lang="ts">
  import { onMount } from "svelte";
  import { renderWorldIndicator } from "./pixi/worldIndicator";

  // Config, not hardcoded: set via .env / VITE_* at build time.
  const apiBase = import.meta.env.VITE_API_BASE_URL ?? "http://localhost:8080";
  const worldId = import.meta.env.VITE_WORLD_ID ?? "1";

  type WorldStatus = {
    world_id: number;
    lifecycle: string;
  };

  let status = $state<WorldStatus | null>(null);
  let error = $state<string | null>(null);
  let canvasEl = $state<HTMLDivElement | null>(null);

  async function loadStatus() {
    try {
      const res = await fetch(`${apiBase}/worlds/${worldId}/status`);
      if (!res.ok) {
        error = `status request failed: HTTP ${res.status}`;
        return;
      }
      status = await res.json();
      error = null;
    } catch (e) {
      error = `status request failed: ${e}`;
    }
  }

  onMount(() => {
    loadStatus();
    const interval = setInterval(loadStatus, 2000);
    return () => clearInterval(interval);
  });

  $effect(() => {
    if (canvasEl && status) {
      renderWorldIndicator(canvasEl, status.lifecycle);
    }
  });
</script>

<main>
  <h1>Genesis Observatory</h1>
  <p class="world-id">World {worldId} — reading from {apiBase}</p>

  {#if error}
    <p class="error" data-testid="status-error">{error}</p>
  {:else if status}
    <p class="lifecycle" data-testid="status-lifecycle">
      Lifecycle: <strong>{status.lifecycle}</strong>
    </p>
  {:else}
    <p>Loading…</p>
  {/if}

  <div bind:this={canvasEl} class="world-canvas" data-testid="world-canvas"></div>
</main>

<style>
  main {
    font-family: system-ui, sans-serif;
    max-width: 640px;
    margin: 2rem auto;
    text-align: center;
  }
  .world-id {
    color: #888;
    font-size: 0.9rem;
  }
  .error {
    color: #c0392b;
  }
  .lifecycle {
    font-size: 1.2rem;
  }
  .world-canvas {
    margin-top: 1rem;
    display: inline-block;
  }
</style>
