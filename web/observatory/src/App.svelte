<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchClockHistory, fetchWorldStatus } from './lib/api';
  import type { ApiResult, ClockHistoryEntry, WorldStatus } from './lib/types';
  import StatusPanel from './components/StatusPanel.svelte';
  import ClockHistoryPanel from './components/ClockHistoryPanel.svelte';
  import WorldCanvas from './components/WorldCanvas.svelte';
  import ReplayPanel from './components/ReplayPanel.svelte';
  import IndividualDetailPanel from './components/IndividualDetailPanel.svelte';
  import CognitiveView from './components/CognitiveView.svelte';
  import TerrainView from './components/TerrainView.svelte';
  import WorldMapView from './components/WorldMapView.svelte';

  // Config, not hardcoded: set via .env / VITE_* at build time.
  const apiBase = import.meta.env.VITE_API_BASE_URL ?? 'http://localhost:8080';

  const initialWorldId = import.meta.env.VITE_WORLD_ID ?? '1';
  let worldIdInput = $state(initialWorldId);
  let activeWorldId = $state(initialWorldId);

  let statusResult = $state<ApiResult<WorldStatus>>({ status: 'loading' });
  let clockResult = $state<ApiResult<ClockHistoryEntry[]>>({ status: 'loading' });

  let lifecycle = $derived(statusResult.status === 'ok' ? statusResult.data.lifecycle : null);

  let replayRegionId = $state<string | null>(null);
  let replayTick = $state<string | null>(null);
  let selectedIndividualId = $state<number | null>(null);

  async function refresh() {
    statusResult = { status: 'loading' };
    clockResult = { status: 'loading' };
    const [status, clock] = await Promise.all([
      fetchWorldStatus(apiBase, activeWorldId),
      fetchClockHistory(apiBase, activeWorldId),
    ]);
    statusResult = status;
    clockResult = clock;
  }

  function viewWorld(event: SubmitEvent) {
    event.preventDefault();
    activeWorldId = worldIdInput;
    refresh();
  }

  onMount(() => {
    refresh();
    const interval = setInterval(refresh, 2000);
    return () => clearInterval(interval);
  });
</script>

<main>
  <header>
    <h1>Genesis Observatory</h1>
    <form onsubmit={viewWorld}>
      <label for="world-id-input">World ID</label>
      <input id="world-id-input" type="text" bind:value={worldIdInput} inputmode="numeric" />
      <button type="submit">View</button>
      <button type="button" onclick={refresh}>Refresh now</button>
    </form>
    <p class="source">Reading world <strong>{activeWorldId}</strong> from {apiBase}</p>
  </header>

  <WorldMapView {apiBase} worldId={activeWorldId} />

  <div class="panels">
    <StatusPanel result={statusResult} />
    <WorldCanvas {lifecycle} />
    <ClockHistoryPanel result={clockResult} />
  </div>

  <div class="panels">
    <ReplayPanel
      {apiBase}
      worldId={activeWorldId}
      bind:activeRegionId={replayRegionId}
      bind:activeTick={replayTick}
      bind:selectedIndividualId
    />
    <TerrainView {apiBase} worldId={activeWorldId} regionId={replayRegionId} bind:tick={replayTick} />
    <IndividualDetailPanel
      {apiBase}
      worldId={activeWorldId}
      regionId={replayRegionId}
      tick={replayTick}
      individualId={selectedIndividualId}
    />
    <CognitiveView
      {apiBase}
      worldId={activeWorldId}
      regionId={replayRegionId}
      tick={replayTick}
      individualId={selectedIndividualId}
    />
  </div>
</main>

<style>
  main {
    max-width: 960px;
    margin: 0 auto;
    padding: var(--space-6) var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-6);
  }

  header {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  form {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  form label {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  #world-id-input {
    width: 6rem;
  }

  .source {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  .panels {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: var(--space-4);
  }

  @media (max-width: 480px) {
    .panels {
      grid-template-columns: 1fr;
    }
  }
</style>
