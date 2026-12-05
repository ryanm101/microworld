<script lang="ts">
  import { onMount } from 'svelte';
  import { fetchChronicleEra, fetchChronicleEvents, fetchWorldMap } from '../lib/api';
  import type { ApiResult, ChronicleEvent, DeathCause, Era, RegionMapSummary } from '../lib/types';

  let {
    apiBase,
    worldId,
  }: {
    apiBase: string;
    worldId: string;
  } = $props();

  /** One row of this dashboard — everything derived here comes from
   * endpoints that already exist (`/map`, `/chronicle/era`,
   * `/chronicle/events`); no new backend surface was needed, since a
   * region's current formal leader and its full election history are
   * both just facts already recorded as real `chronicle::Event::
   * LeadershipChanged` entries in the same event log the News tab
   * already reads. */
  type RegionKpis = {
    regionId: number;
    livingCount: number;
    totalCount: number;
    era: Era | null;
    learningEventCount: number;
    deathCounts: Partial<Record<DeathCause, number>>;
    currentLeader: number | null;
    electionCount: number;
    /** Real arrivals via `chronicle::Event::IndividualMigrated` —
     * SPEC-colonization-and-migration.md. */
    migrationsIn: number;
    /** Real `chronicle::Event::ContactResolved` outcomes —
     * SPEC-migration-trade-and-contact.md — split by the leader's real
     * decision, not just a combined total. */
    friendlyContacts: number;
    adversarialContacts: number;
    /** Real `chronicle::Event::BrainConverted` count —
     * `evolution::lifetime_conversion` actually firing, live. */
    brainConversions: number;
    /** Real `chronicle::Event::MigrationEventTriggered` count — how
     * many times this region, nearing its own carrying capacity, sent
     * a group migration event elsewhere (`region-node`'s
     * `handle_migration_event`). */
    migrationEventsSent: number;
  };

  let result = $state<ApiResult<RegionKpis[]>>({ status: 'loading' });

  // Events that only happen once a real tool-assisted hunt/crafted
  // object/signal association has actually been earned — the same
  // "learning is happening" signal the News tab's era classification is
  // itself derived from, surfaced here as a plain count instead of a
  // sentence.
  const LEARNING_EVENT_KINDS = new Set([
    'ToolAssistedHuntSucceeded',
    'CraftedObject',
    'SignalOutcomeAssociationLearned',
  ]);

  function summarizeRegion(region: RegionMapSummary, era: Era | null, events: ChronicleEvent[]): RegionKpis {
    let learningEventCount = 0;
    const deathCounts: Partial<Record<DeathCause, number>> = {};
    let currentLeader: number | null = null;
    let currentLeaderTick = -1;
    let electionCount = 0;
    let migrationsIn = 0;
    let friendlyContacts = 0;
    let adversarialContacts = 0;
    let brainConversions = 0;
    let migrationEventsSent = 0;

    for (const event of events) {
      const [kind] = Object.keys(event) as (keyof ChronicleEvent)[];
      if (LEARNING_EVENT_KINDS.has(kind)) {
        learningEventCount += 1;
      } else if (kind === 'IndividualDied') {
        const { cause } = (event as { IndividualDied: { cause: DeathCause } }).IndividualDied;
        deathCounts[cause] = (deathCounts[cause] ?? 0) + 1;
      } else if (kind === 'LeadershipChanged') {
        const { new: newLeader, tick } = (
          event as { LeadershipChanged: { new: number | null; tick: number } }
        ).LeadershipChanged;
        electionCount += 1;
        if (tick > currentLeaderTick) {
          currentLeaderTick = tick;
          currentLeader = newLeader;
        }
      } else if (kind === 'IndividualMigrated') {
        migrationsIn += 1;
      } else if (kind === 'ContactResolved') {
        const { friendly } = (event as { ContactResolved: { friendly: boolean } }).ContactResolved;
        if (friendly) {
          friendlyContacts += 1;
        } else {
          adversarialContacts += 1;
        }
      } else if (kind === 'BrainConverted') {
        brainConversions += 1;
      } else if (kind === 'MigrationEventTriggered') {
        migrationEventsSent += 1;
      }
    }

    return {
      regionId: region.region_id,
      livingCount: region.living_count,
      totalCount: region.total_count,
      era,
      learningEventCount,
      deathCounts,
      currentLeader,
      electionCount,
      migrationsIn,
      friendlyContacts,
      adversarialContacts,
      brainConversions,
      migrationEventsSent,
    };
  }

  async function load() {
    result = { status: 'loading' };
    const mapResult = await fetchWorldMap(apiBase, worldId);
    if (mapResult.status !== 'ok') {
      result = mapResult;
      return;
    }
    if (mapResult.data.regions.length === 0) {
      result = { status: 'empty' };
      return;
    }
    const rows = await Promise.all(
      mapResult.data.regions.map(async (region) => {
        const regionId = String(region.region_id);
        const [eraResult, eventsResult] = await Promise.all([
          fetchChronicleEra(apiBase, worldId, regionId),
          fetchChronicleEvents(apiBase, worldId, regionId),
        ]);
        const era = eraResult.status === 'ok' ? eraResult.data.era : null;
        const events = eventsResult.status === 'ok' ? eventsResult.data.events : [];
        return summarizeRegion(region, era, events);
      }),
    );
    rows.sort((a, b) => a.regionId - b.regionId);
    result = { status: 'ok', data: rows };
  }

  const ERA_LABEL: Record<Era, string> = {
    NoToolUse: 'No tool use',
    OpportunisticToolUse: 'Opportunistic tool use',
    RegularToolUse: 'Regular tool use',
  };

  const DEATH_CAUSE_ORDER: DeathCause[] = [
    'Starvation',
    'Exhaustion',
    'Injury',
    'Predation',
    'Dehydration',
    'OldAge',
    'Unknown',
  ];

  function totalDeaths(row: RegionKpis): number {
    return Object.values(row.deathCounts).reduce((sum, count) => sum + (count ?? 0), 0);
  }

  function formatDeathBreakdown(row: RegionKpis): string {
    const parts = DEATH_CAUSE_ORDER.filter((cause) => row.deathCounts[cause]).map(
      (cause) => `${cause}: ${row.deathCounts[cause]}`,
    );
    return parts.length > 0 ? parts.join(', ') : 'none recorded';
  }

  onMount(load);
</script>

<section aria-labelledby="kpi-heading">
  <h2 id="kpi-heading">Population KPIs</h2>
  <p class="hint">
    Survival, learning, and leadership, per region — built entirely from the same real map/
    chronicle data the Live and News tabs already read; nothing here is a separate measurement.
  </p>

  <button type="button" onclick={load}>Refresh now</button>

  <div aria-live="polite" aria-atomic="true">
    {#if result.status === 'loading'}
      <p role="status" data-testid="kpi-loading">Loading KPIs…</p>
    {:else if result.status === 'error'}
      <p role="alert" class="state-error" data-testid="kpi-error">
        Could not load population KPIs: {result.message}
      </p>
    {:else if result.status === 'empty'}
      <p data-testid="kpi-empty">No regions found for world {worldId}.</p>
    {:else}
      <table data-testid="kpi-table">
        <thead>
          <tr>
            <th scope="col">Region</th>
            <th scope="col">Alive / Total</th>
            <th scope="col">Era</th>
            <th scope="col">Learning events</th>
            <th scope="col">Deaths</th>
            <th scope="col">Current leader</th>
            <th scope="col">Elections held</th>
            <th scope="col">Migrations in</th>
            <th scope="col">Contacts (friendly/adversarial)</th>
            <th scope="col">Brain refreshes</th>
            <th scope="col">Migration events sent</th>
          </tr>
        </thead>
        <tbody>
          {#each result.data as row (row.regionId)}
            <tr>
              <td>{row.regionId}</td>
              <td class="mono" data-testid="kpi-survival-{row.regionId}">
                {row.livingCount} / {row.totalCount}
                {#if row.livingCount === 0}
                  <span class="metric-note">(extinct)</span>
                {/if}
              </td>
              <td>
                {#if row.era}
                  <span class="era-badge" data-era={row.era} data-testid="kpi-era-{row.regionId}">
                    {ERA_LABEL[row.era]}
                  </span>
                {:else}
                  <span class="metric-note">unknown</span>
                {/if}
              </td>
              <td class="mono" data-testid="kpi-learning-{row.regionId}">{row.learningEventCount}</td>
              <td data-testid="kpi-deaths-{row.regionId}">
                <span class="mono">{totalDeaths(row)}</span>
                <span class="metric-note">({formatDeathBreakdown(row)})</span>
              </td>
              <td class="mono" data-testid="kpi-leader-{row.regionId}">
                {#if row.currentLeader !== null}
                  {row.currentLeader}
                {:else}
                  <span class="metric-note">none yet</span>
                {/if}
              </td>
              <td class="mono" data-testid="kpi-elections-{row.regionId}">{row.electionCount}</td>
              <td class="mono" data-testid="kpi-migrations-{row.regionId}">{row.migrationsIn}</td>
              <td class="mono" data-testid="kpi-contacts-{row.regionId}">
                {row.friendlyContacts} / {row.adversarialContacts}
              </td>
              <td class="mono" data-testid="kpi-brain-conversions-{row.regionId}">
                {row.brainConversions}
              </td>
              <td class="mono" data-testid="kpi-migration-events-{row.regionId}">{row.migrationEventsSent}</td>
            </tr>
          {/each}
        </tbody>
      </table>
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

  table {
    width: 100%;
    border-collapse: collapse;
    margin-top: var(--space-3);
    font-size: 0.85rem;
  }

  th {
    text-align: left;
    color: var(--color-text-muted);
    font-weight: 500;
    padding: var(--space-2);
    border-bottom: 1px solid var(--color-border);
  }

  td {
    padding: var(--space-2);
    border-bottom: 1px solid var(--color-border);
    vertical-align: top;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .metric-note {
    font-family: initial;
    font-size: 0.8rem;
    color: var(--color-text-muted);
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

  .state-error {
    color: var(--color-status-error);
  }
</style>
