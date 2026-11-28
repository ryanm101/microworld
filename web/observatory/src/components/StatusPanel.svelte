<script lang="ts">
  import type { ApiResult, WorldStatus } from '../lib/types';

  let { result }: { result: ApiResult<WorldStatus> } = $props();

  const LIFECYCLE_LABEL: Record<string, string> = {
    Running: 'Running',
    Paused: 'Paused',
    Checkpointing: 'Checkpointing',
    Pausing: 'Pausing',
    Resuming: 'Resuming',
  };
</script>

<section aria-labelledby="status-heading">
  <h2 id="status-heading">World status</h2>

  <!-- aria-live so screen reader users hear updates without re-navigating -->
  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'loading'}
      <p role="status" data-testid="status-loading">Loading world status…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="status-error">
        Could not load world status: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="status-empty">No status recorded yet for this world.</p>
    {:else}
      <p class="lifecycle" data-testid="status-lifecycle">
        <span class="label">Lifecycle</span>
        <span class="value" data-lifecycle={result.data.lifecycle}>
          {LIFECYCLE_LABEL[result.data.lifecycle] ?? result.data.lifecycle}
        </span>
      </p>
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

  .lifecycle {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
  }

  .label {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  .value {
    font-family: var(--font-mono);
    font-size: 1.1rem;
    font-weight: 600;
  }

  .value[data-lifecycle='Running'] {
    color: var(--color-status-running);
  }
  .value[data-lifecycle='Paused'] {
    color: var(--color-status-paused);
  }
  .value[data-lifecycle='Checkpointing'],
  .value[data-lifecycle='Pausing'],
  .value[data-lifecycle='Resuming'] {
    color: var(--color-status-transitional);
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
