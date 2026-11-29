<script lang="ts">
  import { fetchCognitiveSummary } from '../lib/api';
  import type { ApiResult, CognitiveSummary } from '../lib/types';

  let {
    apiBase,
    worldId,
    regionId,
    tick,
    individualId,
  }: {
    apiBase: string;
    worldId: string;
    regionId: string | null;
    tick: string | null;
    individualId: number | null;
  } = $props();

  let result = $state<ApiResult<CognitiveSummary>>({ status: 'empty' });

  $effect(() => {
    if (individualId === null || regionId === null || tick === null) {
      result = { status: 'empty' };
      return;
    }
    result = { status: 'loading' };
    fetchCognitiveSummary(apiBase, worldId, regionId, tick, String(individualId)).then((r) => {
      result = r;
    });
  });

  // Render-only helper — the API already sorts `per_action` by
  // `action_index`; this just picks the N most prominent entries to
  // keep the table legible rather than dumping every action.
  const TOP_N = 8;
  function topEntries(summary: CognitiveSummary) {
    return [...summary.per_action].sort((a, b) => b.max_abs - a.max_abs).slice(0, TOP_N);
  }
</script>

<section aria-labelledby="cognitive-heading">
  <h2 id="cognitive-heading">Cognitive view</h2>

  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'empty' && individualId === null}
      <p data-testid="cognitive-none-selected">Select an individual above to inspect its brain.</p>
    {:else if result.status === 'loading'}
      <p role="status" data-testid="cognitive-loading">Loading cognitive summary…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="cognitive-error">
        Could not load cognitive summary: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="cognitive-empty">No cognitive data for this individual at this tick.</p>
    {:else}
      {@const s = result.data}
      <dl class="summary" data-testid="cognitive-summary">
        <div><dt>Architecture</dt><dd class="mono">{s.architecture}</dd></div>
        <div>
          <dt>Learned entries</dt>
          <dd class="mono">{s.learned_entries === null ? '—' : s.learned_entries}</dd>
        </div>
      </dl>

      {#if s.per_action.length === 0}
        <p data-testid="cognitive-no-learned-state">
          No learned action values — this architecture has no acquired state to show.
        </p>
      {:else}
        <h3>Strongest learned action values</h3>
        <table data-testid="cognitive-action-table">
          <thead>
            <tr>
              <th scope="col">Action index</th>
              <th scope="col">Mean |value|</th>
              <th scope="col">Max |value|</th>
              <th scope="col">Min |value|</th>
            </tr>
          </thead>
          <tbody>
            {#each topEntries(s) as entry (entry.action_index)}
              <tr>
                <td class="mono">{entry.action_index}</td>
                <td class="mono">{entry.mean_abs.toFixed(3)}</td>
                <td class="mono">{entry.max_abs.toFixed(3)}</td>
                <td class="mono">{entry.min_abs.toFixed(3)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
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
    margin-bottom: var(--space-3);
  }

  h3 {
    margin-top: var(--space-4);
    margin-bottom: var(--space-2);
    font-size: 0.95rem;
    color: var(--color-text-heading);
  }

  .summary {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: var(--space-2) var(--space-3);
  }

  .summary > div {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  dt {
    color: var(--color-text-muted);
    font-size: 0.75rem;
  }

  dd {
    margin: 0;
  }

  .mono {
    font-family: var(--font-mono);
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.85rem;
  }

  th,
  td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-bottom: 1px solid var(--color-border);
  }

  th {
    color: var(--color-text-muted);
    font-weight: 500;
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
