<script lang="ts">
  import type { ApiResult, ClockHistoryEntry } from '../lib/types';

  let { result }: { result: ApiResult<ClockHistoryEntry[]> } = $props();
</script>

<section aria-labelledby="clock-heading">
  <h2 id="clock-heading">Recent ticks</h2>

  {#if result.status === 'loading'}
    <p role="status" data-testid="clock-loading">Loading tick history…</p>
  {:else if result.status === 'error'}
    <p role="alert" class="state-error" data-testid="clock-error">
      Could not load tick history: {result.message}
    </p>
  {:else if result.status === 'empty'}
    <p data-testid="clock-empty">No ticks recorded yet for this world.</p>
  {:else}
    <table data-testid="clock-table">
      <caption class="visually-hidden">Most recently authorized simulation ticks, newest first</caption>
      <thead>
        <tr>
          <th scope="col">Authorized tick</th>
        </tr>
      </thead>
      <tbody>
        {#each result.data as entry (entry.authorized_tick)}
          <tr>
            <td class="tick">{entry.authorized_tick}</td>
          </tr>
        {/each}
      </tbody>
    </table>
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
    margin-bottom: var(--space-3);
  }

  table {
    width: 100%;
    border-collapse: collapse;
    max-height: 12rem;
  }

  th {
    text-align: left;
    color: var(--color-text-muted);
    font-size: 0.8rem;
    font-weight: 500;
    padding: var(--space-1) 0;
    border-bottom: 1px solid var(--color-border);
  }

  .tick {
    font-family: var(--font-mono);
    padding: var(--space-1) 0;
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
