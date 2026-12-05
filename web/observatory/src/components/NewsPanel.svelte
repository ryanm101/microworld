<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchChronicleDigest } from '../lib/api';
  import type { ApiResult, ChronicleEvent, Digest, DigestPeriodQuery, PopulationLabel } from '../lib/types';

  let {
    apiBase,
    worldId,
    activeRegionId = $bindable(null),
  }: {
    apiBase: string;
    worldId: string;
    activeRegionId: string | null;
  } = $props();

  const PERIODS: { value: DigestPeriodQuery; label: string }[] = [
    { value: 'daily', label: 'Daily' },
    { value: 'weekly', label: 'Weekly' },
    { value: 'monthly', label: 'Monthly' },
    { value: 'yearly', label: 'Yearly' },
  ];

  // Seeded from the App-level bound state, not a hardcoded literal — the
  // same reason ReplayPanel.svelte seeds `regionIdInput` from
  // `activeRegionId`: this component unmounts/remounts on every Live/
  // Historic/News tab switch, and a hardcoded '1' would silently discard
  // whatever region the user had already picked on a prior visit to this
  // tab.
  let regionIdInput = $state(activeRegionId ?? '1');
  let period = $state<DigestPeriodQuery>('daily');
  let result = $state<ApiResult<Digest>>({ status: 'loading' });

  /** Fetches a digest without resetting the period selection — used for
   * both the initial/remount load and a period-button click, where only
   * the digest data itself should change. */
  async function fetchDigestFor(regionId: string, forPeriod: DigestPeriodQuery) {
    result = { status: 'loading' };
    result = await fetchChronicleDigest(apiBase, worldId, regionId, forPeriod);
  }

  async function loadDigest(event: SubmitEvent) {
    event.preventDefault();
    activeRegionId = regionIdInput;
    await fetchDigestFor(regionIdInput, period);
  }

  async function selectPeriod(next: DigestPeriodQuery) {
    period = next;
    await fetchDigestFor(regionIdInput, period);
  }

  /** Renders a [0, 1] fraction (`cooperation_rate`/`aggression_rate`) as a
   * percentage string, one decimal place — consistent with how
   * `resource_inequality`/other panels format derived numbers in this
   * codebase (see `formatInequality` below for the sibling convention). */
  function formatRate(rate: number): string {
    return `${(rate * 100).toFixed(1)}%`;
  }

  /** Renders the Gini coefficient as a plain decimal, two places — same
   * `toFixed(2)` convention `IndividualDetailPanel.svelte` already uses
   * for its own `0`–`1`-ish biological measurements (health/hunger/etc),
   * rather than a percentage: a Gini coefficient is conventionally read
   * as a plain 0–1 decimal, not a percent. */
  function formatInequality(value: number): string {
    return value.toFixed(2);
  }

  function renderPopulationLabel(label: PopulationLabel): string {
    if ('Default' in label) {
      return `Region ${label.Default} Population`;
    }
    return label.SelfChosen;
  }

  // Mirrors `era.rs`'s three reachable Stone-Age sub-stages into a
  // friendlier display label — purely cosmetic formatting of an already
  // real, already-earned classification, not a new judgment.
  const ERA_LABEL: Record<string, string> = {
    NoToolUse: 'No tool use',
    OpportunisticToolUse: 'Opportunistic tool use',
    RegularToolUse: 'Regular tool use',
  };

  const DEATH_CAUSE_LABEL: Record<string, string> = {
    Starvation: 'starvation',
    Exhaustion: 'exhaustion',
    Injury: 'an injury',
    Predation: 'a predator attack',
    Dehydration: 'dehydration',
    OldAge: 'old age',
    Unknown: 'an undetermined cause',
  };

  const LEADERSHIP_CHANGE_LABEL: Record<string, string> = {
    FirstElection: 'the population elected its first leader',
    Rebellion: 'a rebellion deposed the sitting leader',
    Succession: "the leader died and a successor took power",
    TermCompleted: "the leader's term ended and a new election was held",
  };

  function renderEventSummary(event: ChronicleEvent): string {
    if ('ToolAssistedHuntSucceeded' in event) {
      const { individual, tick } = event.ToolAssistedHuntSucceeded;
      return `Tick ${tick} — individual ${individual} completed a tool-assisted hunt`;
    }
    if ('ScavengedCarrion' in event) {
      const { individual, tick } = event.ScavengedCarrion;
      return `Tick ${tick} — individual ${individual} scavenged carrion`;
    }
    if ('CraftedObject' in event) {
      const { individual, tick } = event.CraftedObject;
      return `Tick ${tick} — individual ${individual} crafted a tool`;
    }
    if ('SignalOutcomeAssociationLearned' in event) {
      const { individual, tick } = event.SignalOutcomeAssociationLearned;
      return `Tick ${tick} — individual ${individual} learned a signal association`;
    }
    if ('SustainableHarvestObserved' in event) {
      const { individual, tick } = event.SustainableHarvestObserved;
      return `Tick ${tick} — individual ${individual} harvested sustainably`;
    }
    if ('IndividualDied' in event) {
      const { individual, cause, tick } = event.IndividualDied;
      return `Tick ${tick} — individual ${individual} died of ${DEATH_CAUSE_LABEL[cause] ?? cause}`;
    }
    if ('EraTransitioned' in event) {
      return `Tick ${event.EraTransitioned.tick} — the population's era classification changed`;
    }
    if ('PopulationNamed' in event) {
      return `Tick ${event.PopulationNamed.tick} — the population chose a name`;
    }
    if ('LeadershipChanged' in event) {
      const { reason, tick } = event.LeadershipChanged;
      return `Tick ${tick} — ${LEADERSHIP_CHANGE_LABEL[reason] ?? reason}`;
    }
    if ('IndividualMigrated' in event) {
      const { individual, tick } = event.IndividualMigrated;
      return `Tick ${tick} — individual ${individual} migrated into the region from a neighbour`;
    }
    if ('ContactResolved' in event) {
      const { friendly, tick } = event.ContactResolved;
      return friendly
        ? `Tick ${tick} — a border meeting resolved peacefully and resources were traded`
        : `Tick ${tick} — a border meeting turned into a skirmish`;
    }
    if ('BrainConverted' in event) {
      const { individual, tick } = event.BrainConverted;
      return `Tick ${tick} — individual ${individual}'s experience was reorganized at a real life milestone`;
    }
    const { count, destination_region, tick } = event.MigrationEventTriggered;
    return `Tick ${tick} — a migration event sent ${count} individuals to region ${destination_region} to found a new settlement`;
  }

  onMount(() => {
    fetchDigestFor(regionIdInput, period);
  });
</script>

<section aria-labelledby="news-heading">
  <h2 id="news-heading">News</h2>
  <p class="hint">
    The chronicle's periodic digest: a read-only report of observed milestones, era, and social
    dynamics. It never affects the simulation it describes.
  </p>

  <form onsubmit={loadDigest}>
    <label for="news-region-input">Region</label>
    <input id="news-region-input" type="text" inputmode="numeric" bind:value={regionIdInput} />
    <button type="submit">Load digest</button>
  </form>

  <div class="period-row" role="group" aria-label="Digest period">
    {#each PERIODS as option (option.value)}
      <button
        type="button"
        class="period"
        class:active={period === option.value}
        aria-current={period === option.value}
        onclick={() => selectPeriod(option.value)}
      >
        {option.label}
      </button>
    {/each}
  </div>

  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'loading'}
      <p role="status" data-testid="news-loading">Loading digest…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="news-error">
        Could not load the chronicle digest: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="news-empty">
        No chronicle digest found for region {activeRegionId ?? regionIdInput} yet — this region has no
        checkpoint on disk.
      </p>
    {:else}
      <div class="digest" data-testid="news-digest">
        <header class="digest-header">
          <h3 data-testid="news-population-label">
            {renderPopulationLabel(result.data.population_label)}
          </h3>
          <span class="era-badge" data-era={result.data.era} data-testid="news-era">
            {ERA_LABEL[result.data.era] ?? result.data.era}
          </span>
        </header>

        <p data-testid="news-era-sentence">{result.data.narration.era_sentence}</p>
        <p data-testid="news-dynamics-sentence">{result.data.narration.dynamics_sentence}</p>
        <p data-testid="news-events-sentence">{result.data.narration.events_sentence}</p>

        <h3>Metrics</h3>
        <p class="hint">The raw numbers behind the dynamics sentence above.</p>
        <dl class="metrics" data-testid="news-metrics">
          <div>
            <dt>Cooperation rate</dt>
            <dd class="mono" data-testid="news-metric-cooperation">
              {formatRate(result.data.dynamics.cooperation_rate)}
            </dd>
          </div>
          <div>
            <dt>Aggression rate</dt>
            <dd class="mono" data-testid="news-metric-aggression">
              {formatRate(result.data.dynamics.aggression_rate)}
            </dd>
          </div>
          <div>
            <dt>Resource inequality (Gini)</dt>
            <dd class="mono" data-testid="news-metric-inequality">
              {formatInequality(result.data.dynamics.resource_inequality)}
            </dd>
          </div>
          <div>
            <dt>Interactions recorded</dt>
            <dd class="mono" data-testid="news-metric-interactions">
              {result.data.dynamics.total_interactions}
              {#if result.data.dynamics.total_interactions === 0}
                <span class="metric-note">(no interactions recorded yet)</span>
              {/if}
            </dd>
          </div>
        </dl>

        {#if result.data.highlighted_events.length > 0}
          <ul class="event-list" data-testid="news-event-list">
            {#each result.data.highlighted_events as event, index (index)}
              <li>{renderEventSummary(event)}</li>
            {/each}
          </ul>
        {/if}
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
    margin-bottom: var(--space-3);
  }

  form label {
    color: var(--color-text-muted);
    font-size: 0.85rem;
  }

  #news-region-input {
    width: 5rem;
  }

  .period-row {
    display: flex;
    gap: var(--space-1);
    margin-bottom: var(--space-4);
  }

  .period {
    font-size: 0.85rem;
    padding: var(--space-1) var(--space-3);
  }

  .period.active {
    background: var(--color-surface-raised);
    border-color: var(--color-focus);
    color: var(--color-text-heading);
  }

  .digest {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .digest-header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-2);
    flex-wrap: wrap;
  }

  .era-badge {
    font-family: var(--font-mono);
    font-size: 0.75rem;
    color: var(--color-text-muted);
    border: 1px solid var(--color-border);
    border-radius: var(--radius);
    padding: var(--space-1) var(--space-2);
    white-space: nowrap;
  }

  .era-badge[data-era='RegularToolUse'] {
    color: var(--color-status-running);
  }

  .era-badge[data-era='OpportunisticToolUse'] {
    color: var(--color-status-paused);
  }

  h3 {
    margin-top: var(--space-2);
    margin-bottom: 0;
    font-size: 0.95rem;
    color: var(--color-text-heading);
  }

  .metrics {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(160px, 1fr));
    gap: var(--space-2) var(--space-3);
    margin: 0;
  }

  .metrics > div {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .metrics dt {
    color: var(--color-text-muted);
    font-size: 0.75rem;
  }

  .metrics dd {
    margin: 0;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .metric-note {
    font-family: initial;
    font-size: 0.8rem;
    color: var(--color-text-muted);
  }

  .event-list {
    margin: 0;
    padding-left: var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    font-size: 0.9rem;
  }

  .state-error {
    color: var(--color-status-error);
  }
</style>
