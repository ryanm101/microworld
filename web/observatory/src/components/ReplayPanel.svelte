<script lang="ts">
  import { fetchReplaySnapshot } from '../lib/api';
  import type { ApiResult, ReplaySnapshot } from '../lib/types';

  let {
    apiBase,
    worldId,
    activeRegionId = $bindable(null),
    activeTick = $bindable(null),
    selectedIndividualId = $bindable(null),
  }: {
    apiBase: string;
    worldId: string;
    activeRegionId: string | null;
    activeTick: string | null;
    selectedIndividualId: number | null;
  } = $props();

  let regionIdInput = $state('1');
  let tickInput = $state('0');
  let result = $state<ApiResult<ReplaySnapshot>>({ status: 'empty' });

  async function loadSnapshot(event: SubmitEvent) {
    event.preventDefault();
    activeRegionId = regionIdInput;
    activeTick = tickInput;
    selectedIndividualId = null;
    result = { status: 'loading' };
    result = await fetchReplaySnapshot(apiBase, worldId, activeRegionId, activeTick);
  }

  function selectIndividual(id: number) {
    selectedIndividualId = id;
  }
</script>

<section aria-labelledby="replay-heading">
  <h2 id="replay-heading">Historical replay</h2>
  <p class="hint">
    Reconstructs a snapshot from a checkpoint already on disk — it does not advance or affect the
    running world.
  </p>

  <form onsubmit={loadSnapshot}>
    <label for="replay-region-input">Region</label>
    <input id="replay-region-input" type="text" inputmode="numeric" bind:value={regionIdInput} />
    <label for="replay-tick-input">Tick</label>
    <input id="replay-tick-input" type="text" inputmode="numeric" bind:value={tickInput} />
    <button type="submit">Load snapshot</button>
  </form>

  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'loading'}
      <p role="status" data-testid="replay-loading">Loading checkpoint…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="replay-error">
        Could not load replay snapshot: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="replay-empty">
        No checkpoint found for region {activeRegionId ?? regionIdInput} at tick
        {activeTick ?? tickInput}.
      </p>
    {:else if result.data.population === null}
      <p data-testid="replay-no-population">
        Checkpoint at tick {result.data.captured_tick} has no population data (infrastructure-only
        checkpoint).
      </p>
    {:else if result.data.population.length === 0}
      <p data-testid="replay-empty-population">
        Checkpoint at tick {result.data.captured_tick} recorded zero individuals in this region.
      </p>
    {:else}
      <div class="table-scroll">
        <table data-testid="replay-population-table">
          <caption class="visually-hidden">
            Individuals in region {result.data.region_id} at tick {result.data.captured_tick}
          </caption>
          <thead>
            <tr>
              <th scope="col">ID</th>
              <th scope="col">Age (ticks)</th>
              <th scope="col">Health</th>
              <th scope="col">Alive</th>
              <th scope="col">Generation</th>
              <th scope="col"><span class="visually-hidden">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {#each result.data.population as individual (individual.id)}
              <tr aria-current={selectedIndividualId === individual.id ? 'true' : undefined}>
                <td class="mono">{individual.id}</td>
                <td class="mono">{individual.age_ticks.toFixed(0)}</td>
                <td class="mono">{individual.health.toFixed(2)}</td>
                <td>
                  <span class="alive-dot" data-alive={individual.alive} aria-hidden="true"></span>
                  {individual.alive ? 'Alive' : 'Dead'}
                </td>
                <td class="mono">{individual.generation}</td>
                <td>
                  <button type="button" onclick={() => selectIndividual(individual.id)}>
                    View
                  </button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </div>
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
    margin-bottom: var(--space-4);
  }

  form label {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  #replay-region-input,
  #replay-tick-input {
    width: 5rem;
  }

  /* The grid column this panel sits in (see App.svelte's `.panels`) can be
     as narrow as ~220px, far less than this table's natural width —
     without this, the table silently overflows into the next grid
     column, where it's invisible (hidden behind that panel's opaque
     background) yet still intercepts clicks meant for its own "View"
     buttons. */
  .table-scroll {
    overflow-x: auto;
  }

  table {
    width: 100%;
    min-width: 28rem;
    border-collapse: collapse;
  }

  th {
    text-align: left;
    color: var(--color-text-muted);
    font-size: 0.8rem;
    font-weight: 500;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--color-border);
  }

  td {
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--color-border);
  }

  .mono {
    font-family: var(--font-mono);
  }

  tr[aria-current='true'] {
    background: var(--color-surface-raised);
  }

  .alive-dot {
    display: inline-block;
    width: 0.5rem;
    height: 0.5rem;
    border-radius: 50%;
    margin-right: var(--space-1);
    background: var(--color-status-unknown);
  }

  .alive-dot[data-alive='true'] {
    background: var(--color-status-running);
  }

  .alive-dot[data-alive='false'] {
    background: var(--color-status-error);
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
