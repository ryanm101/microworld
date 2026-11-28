<script lang="ts">
  import { fetchIndividualDetail } from '../lib/api';
  import type { ApiResult, IndividualDetail } from '../lib/types';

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

  let result = $state<ApiResult<IndividualDetail>>({ status: 'empty' });

  $effect(() => {
    if (individualId === null || regionId === null || tick === null) {
      result = { status: 'empty' };
      return;
    }
    result = { status: 'loading' };
    fetchIndividualDetail(apiBase, worldId, regionId, tick, String(individualId)).then((r) => {
      result = r;
    });
  });

  const TRAIT_LABELS: Record<string, string> = {
    strength: 'Strength',
    endurance: 'Endurance',
    movement_speed: 'Movement speed',
    sensory_acuity: 'Sensory acuity',
    curiosity: 'Curiosity',
    aggression: 'Aggression',
    sociability: 'Sociability',
    risk_tolerance: 'Risk tolerance',
    metabolic_efficiency: 'Metabolic efficiency',
    lifespan_ticks: 'Lifespan (ticks)',
    fertility: 'Fertility',
  };
</script>

<section aria-labelledby="individual-heading">
  <h2 id="individual-heading">Individual detail</h2>

  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'empty' && individualId === null}
      <p data-testid="individual-none-selected">
        Load a replay snapshot above and select an individual to inspect it.
      </p>
    {:else if result.status === 'loading'}
      <p role="status" data-testid="individual-loading">Loading individual…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="individual-error">
        Could not load individual: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="individual-empty">No individual with that id at this tick/region.</p>
    {:else}
      {@const d = result.data}
      <dl class="vitals" data-testid="individual-detail">
        <div><dt>ID</dt><dd class="mono">{d.id}</dd></div>
        <div><dt>Region</dt><dd class="mono">{d.region}</dd></div>
        <div>
          <dt>Status</dt>
          <dd>
            <span class="alive-dot" data-alive={d.alive} aria-hidden="true"></span>
            {d.alive ? 'Alive' : 'Dead'} · {d.sex}
          </dd>
        </div>
        <div><dt>Age (ticks)</dt><dd class="mono">{d.age_ticks.toFixed(0)}</dd></div>
        <div><dt>Health</dt><dd class="mono">{d.health.toFixed(2)}</dd></div>
        <div><dt>Hunger</dt><dd class="mono">{d.hunger.toFixed(2)}</dd></div>
        <div><dt>Thirst</dt><dd class="mono">{d.thirst.toFixed(2)}</dd></div>
        <div><dt>Energy</dt><dd class="mono">{d.energy.toFixed(2)}</dd></div>
        <div><dt>Temperature</dt><dd class="mono">{d.temperature.toFixed(2)}</dd></div>
        <div><dt>Pain</dt><dd class="mono">{d.pain.toFixed(2)}</dd></div>
        <div><dt>Carried resources</dt><dd class="mono">{d.carried_resources.toFixed(2)}</dd></div>
        <div><dt>Brain architecture</dt><dd class="mono">{d.brain_architecture}</dd></div>
        <div><dt>Generation</dt><dd class="mono">{d.generation}</dd></div>
        <div>
          <dt>Parents</dt>
          <dd class="mono">
            {#if d.parent_a === null && d.parent_b === null}
              none (founder)
            {:else}
              {d.parent_a} &amp; {d.parent_b}
            {/if}
          </dd>
        </div>
      </dl>

      <h3>Inherited traits</h3>
      <dl class="traits">
        {#each Object.entries(TRAIT_LABELS) as [key, label] (key)}
          <div>
            <dt>{label}</dt>
            <dd class="mono">{(d.traits[key as keyof typeof d.traits] as number).toFixed(2)}</dd>
          </div>
        {/each}
      </dl>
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

  dl {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: var(--space-2) var(--space-3);
  }

  dl > div {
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
