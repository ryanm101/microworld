<script lang="ts">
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
  import NewsPanel from './components/NewsPanel.svelte';
  import KpiPanel from './components/KpiPanel.svelte';

  // Config, not hardcoded: set via .env / VITE_* at build time.
  const apiBase = import.meta.env.VITE_API_BASE_URL ?? 'http://localhost:8080';

  const initialWorldId = import.meta.env.VITE_WORLD_ID ?? '1';
  let worldIdInput = $state(initialWorldId);
  let activeWorldId = $state(initialWorldId);

  // The two parts of the observatory are deliberately separate views, not
  // just visually grouped panels: "Live" polls the running cluster and
  // shows it as it lands; "Historic" queries persisted replay snapshots
  // from Postgres. Only the active view's components are mounted, so
  // switching to Historic stops the Live polling loop instead of letting
  // it run unseen in the background.
  type Tab = 'live' | 'historic' | 'news' | 'kpis';
  let activeTab = $state<Tab>('live');

  let statusResult = $state<ApiResult<WorldStatus>>({ status: 'loading' });
  let clockResult = $state<ApiResult<ClockHistoryEntry[]>>({ status: 'loading' });

  let lifecycle = $derived(statusResult.status === 'ok' ? statusResult.data.lifecycle : null);

  let replayRegionId = $state<string | null>(null);
  let replayTick = $state<string | null>(null);
  let selectedIndividualId = $state<number | null>(null);
  let newsRegionId = $state<string | null>(null);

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
    if (activeTab === 'live') {
      refresh();
    }
  }

  // Tied to `activeTab` via `$effect` rather than a single `onMount`
  // interval gated by an `if` inside the callback: that older shape
  // left the interval running forever regardless of tab (the `if` was
  // just a no-op skip), so "Historic stops Live's polling" wasn't
  // actually true — it was one guard away from silently reintroducing
  // background polling. Re-running this effect on every `activeTab`
  // change means its cleanup genuinely clears the old interval before
  // deciding whether to start a new one.
  $effect(() => {
    if (activeTab !== 'live') {
      return;
    }
    refresh();
    const interval = setInterval(refresh, 2000);
    return () => clearInterval(interval);
  });
</script>

<main>
  <header>
    <div class="title-row">
      <h1>Genesis Observatory</h1>
      <nav class="tabs" aria-label="View">
        <button
          type="button"
          class="tab"
          class:active={activeTab === 'live'}
          aria-current={activeTab === 'live'}
          onclick={() => (activeTab = 'live')}
        >
          <span class="live-dot" aria-hidden="true"></span>
          Live
        </button>
        <button
          type="button"
          class="tab"
          class:active={activeTab === 'historic'}
          aria-current={activeTab === 'historic'}
          onclick={() => (activeTab = 'historic')}
        >
          Historic
        </button>
        <button
          type="button"
          class="tab"
          class:active={activeTab === 'news'}
          aria-current={activeTab === 'news'}
          onclick={() => (activeTab = 'news')}
        >
          News
        </button>
        <button
          type="button"
          class="tab"
          class:active={activeTab === 'kpis'}
          aria-current={activeTab === 'kpis'}
          onclick={() => (activeTab = 'kpis')}
        >
          KPIs
        </button>
      </nav>
    </div>
    <form onsubmit={viewWorld}>
      <label for="world-id-input">World ID</label>
      <input id="world-id-input" type="text" bind:value={worldIdInput} inputmode="numeric" />
      <button type="submit">View</button>
      {#if activeTab === 'live'}
        <button type="button" onclick={refresh}>Refresh now</button>
      {/if}
    </form>
    <p class="source">Reading world <strong>{activeWorldId}</strong> from {apiBase}</p>
  </header>

  {#if activeTab === 'live'}
    <WorldMapView {apiBase} worldId={activeWorldId} />

    <div class="panels">
      <StatusPanel result={statusResult} />
      <WorldCanvas {lifecycle} />
      <ClockHistoryPanel result={clockResult} />
    </div>
  {:else if activeTab === 'historic'}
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
  {:else if activeTab === 'news'}
    <div class="panels">
      <NewsPanel {apiBase} worldId={activeWorldId} bind:activeRegionId={newsRegionId} />
    </div>
  {:else}
    <div class="panels">
      <KpiPanel {apiBase} worldId={activeWorldId} />
    </div>
  {/if}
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
    padding-bottom: var(--space-4);
    border-bottom: 1px solid var(--color-border);
  }

  .title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    flex-wrap: wrap;
  }

  .tabs {
    display: flex;
    gap: var(--space-1);
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius);
    padding: 2px;
  }

  .tab {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    background: transparent;
    border: 1px solid transparent;
    padding: var(--space-2) var(--space-4);
    font-size: 0.85rem;
    color: var(--color-text-muted);
  }

  .tab:hover {
    color: var(--color-text);
    border-color: transparent;
  }

  .tab.active {
    background: var(--color-surface-raised);
    border-color: var(--color-border);
    color: var(--color-text-heading);
  }

  .live-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--color-status-running);
    box-shadow: 0 0 0 2px rgba(63, 185, 80, 0.25);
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
