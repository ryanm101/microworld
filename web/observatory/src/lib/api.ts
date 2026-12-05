import type {
  ActionValueStats,
  ApiResult,
  ChronicleEraResponse,
  ChronicleEvent,
  ChronicleEventsResponse,
  ClockHistoryEntry,
  ClockHistoryResponse,
  CognitiveSummary,
  DeathCause,
  Digest,
  DigestPeriodQuery,
  Era,
  IndividualDetail,
  IndividualSummary,
  LeadershipChangeReason,
  Narration,
  Position,
  PopulationLabel,
  RegionMapSummary,
  ReplaySnapshot,
  TerrainGrid,
  TerrainTile,
  TraitSummary,
  WorldMap,
  WorldStatus,
} from './types';

/** Third-party/network responses are untrusted input — shape-check before
 * use rather than trusting `res.json()`'s inferred type. */
function isWorldStatus(value: unknown): value is WorldStatus {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as Record<string, unknown>).world_id === 'number' &&
    typeof (value as Record<string, unknown>).lifecycle === 'string'
  );
}

function isClockHistoryEntry(value: unknown): value is ClockHistoryEntry {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as Record<string, unknown>).id === 'number' &&
    typeof (value as Record<string, unknown>).authorized_tick === 'number'
  );
}

function isClockHistoryResponse(value: unknown): value is ClockHistoryResponse {
  return (
    typeof value === 'object' &&
    value !== null &&
    Array.isArray((value as Record<string, unknown>).data) &&
    ((value as Record<string, unknown>).data as unknown[]).every(isClockHistoryEntry) &&
    ('next_cursor' in (value as Record<string, unknown>))
  );
}

function isPosition(value: unknown): value is Position {
  const v = value as Record<string, unknown>;
  return typeof value === 'object' && value !== null && typeof v.x === 'number' && typeof v.y === 'number';
}

function isIndividualSummary(value: unknown): value is IndividualSummary {
  const v = value as Record<string, unknown>;
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof v.id === 'number' &&
    typeof v.region === 'number' &&
    typeof v.age_ticks === 'number' &&
    typeof v.health === 'number' &&
    typeof v.alive === 'boolean' &&
    typeof v.generation === 'number' &&
    isPosition(v.position)
  );
}

function isReplaySnapshot(value: unknown): value is ReplaySnapshot {
  const v = value as Record<string, unknown>;
  if (
    typeof value !== 'object' ||
    value === null ||
    typeof v.world_id !== 'number' ||
    typeof v.region_id !== 'number' ||
    typeof v.captured_tick !== 'number' ||
    typeof v.schema_version !== 'number'
  ) {
    return false;
  }
  // `population` is `null` for an infra-only checkpoint — that is a
  // valid shape, not a missing field.
  return v.population === null || (Array.isArray(v.population) && v.population.every(isIndividualSummary));
}

function isTraitSummary(value: unknown): value is TraitSummary {
  const keys: (keyof TraitSummary)[] = [
    'strength',
    'endurance',
    'movement_speed',
    'sensory_acuity',
    'curiosity',
    'aggression',
    'sociability',
    'risk_tolerance',
    'metabolic_efficiency',
    'lifespan_ticks',
    'fertility',
  ];
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return keys.every((key) => typeof v[key] === 'number');
}

function isIndividualDetail(value: unknown): value is IndividualDetail {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.id === 'number' &&
    typeof v.region === 'number' &&
    typeof v.alive === 'boolean' &&
    typeof v.sex === 'string' &&
    typeof v.age_ticks === 'number' &&
    typeof v.health === 'number' &&
    typeof v.brain_architecture === 'string' &&
    typeof v.generation === 'number' &&
    (v.parent_a === null || typeof v.parent_a === 'number') &&
    (v.parent_b === null || typeof v.parent_b === 'number') &&
    isPosition(v.position) &&
    isTraitSummary(v.traits)
  );
}

function isTerrainTile(value: unknown): value is TerrainTile {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.x === 'number' &&
    typeof v.y === 'number' &&
    typeof v.terrain === 'string' &&
    typeof v.elevation === 'number'
  );
}

function isTerrainGrid(value: unknown): value is TerrainGrid {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.region_id === 'number' &&
    typeof v.seed === 'number' &&
    typeof v.size === 'number' &&
    Array.isArray(v.tiles) &&
    v.tiles.every(isTerrainTile)
  );
}

function isRegionMapSummary(value: unknown): value is RegionMapSummary {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.region_id === 'number' &&
    isPosition(v.origin) &&
    typeof v.latest_tick === 'number' &&
    typeof v.living_count === 'number' &&
    typeof v.total_count === 'number' &&
    Array.isArray(v.individuals) &&
    v.individuals.every(isIndividualSummary)
  );
}

function isWorldMap(value: unknown): value is WorldMap {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.world_id === 'number' && Array.isArray(v.regions) && v.regions.every(isRegionMapSummary)
  );
}

function isActionValueStats(value: unknown): value is ActionValueStats {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.action_index === 'number' &&
    typeof v.mean_abs === 'number' &&
    typeof v.max_abs === 'number' &&
    typeof v.min_abs === 'number'
  );
}

function isCognitiveSummary(value: unknown): value is CognitiveSummary {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.architecture === 'string' &&
    (v.learned_entries === null || typeof v.learned_entries === 'number') &&
    Array.isArray(v.per_action) &&
    v.per_action.every(isActionValueStats)
  );
}

const ERAS: readonly Era[] = ['NoToolUse', 'OpportunisticToolUse', 'RegularToolUse'];

function isEra(value: unknown): value is Era {
  return typeof value === 'string' && (ERAS as readonly string[]).includes(value);
}

const DEATH_CAUSES: readonly DeathCause[] = [
  'Starvation',
  'Exhaustion',
  'Injury',
  'Predation',
  'Dehydration',
  'OldAge',
  'Unknown',
];

function isDeathCause(value: unknown): value is DeathCause {
  return typeof value === 'string' && (DEATH_CAUSES as readonly string[]).includes(value);
}

const LEADERSHIP_CHANGE_REASONS: readonly LeadershipChangeReason[] = [
  'FirstElection',
  'Rebellion',
  'Succession',
  'TermCompleted',
];

function isLeadershipChangeReason(value: unknown): value is LeadershipChangeReason {
  return typeof value === 'string' && (LEADERSHIP_CHANGE_REASONS as readonly string[]).includes(value);
}

function isChronicleEvent(value: unknown): value is ChronicleEvent {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  const keys = Object.keys(v);
  if (keys.length !== 1) {
    return false;
  }
  const [kind] = keys;
  const payload = v[kind] as Record<string, unknown>;
  if (typeof payload !== 'object' || payload === null) {
    return false;
  }
  switch (kind) {
    case 'ToolAssistedHuntSucceeded':
    case 'ScavengedCarrion':
    case 'CraftedObject':
    case 'SignalOutcomeAssociationLearned':
    case 'SustainableHarvestObserved':
      return typeof payload.individual === 'number' && typeof payload.tick === 'number';
    case 'IndividualDied':
      return (
        typeof payload.individual === 'number' &&
        typeof payload.tick === 'number' &&
        isDeathCause(payload.cause)
      );
    case 'EraTransitioned':
    case 'PopulationNamed':
      return typeof payload.tick === 'number';
    case 'LeadershipChanged':
      return (
        (payload.previous === null || typeof payload.previous === 'number') &&
        (payload.new === null || typeof payload.new === 'number') &&
        isLeadershipChangeReason(payload.reason) &&
        typeof payload.tick === 'number'
      );
    case 'IndividualMigrated':
      return (
        typeof payload.individual === 'number' &&
        typeof payload.source_region === 'number' &&
        typeof payload.tick === 'number'
      );
    case 'ContactResolved':
      return (
        typeof payload.individual === 'number' &&
        typeof payload.friendly === 'boolean' &&
        typeof payload.tick === 'number'
      );
    case 'BrainConverted':
      return (
        typeof payload.individual === 'number' &&
        typeof payload.weights_transferred === 'boolean' &&
        typeof payload.tick === 'number'
      );
    case 'MigrationEventTriggered':
      return (
        typeof payload.source_region === 'number' &&
        typeof payload.destination_region === 'number' &&
        typeof payload.count === 'number' &&
        typeof payload.tick === 'number'
      );
    default:
      return false;
  }
}

function isPopulationLabel(value: unknown): value is PopulationLabel {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  const keys = Object.keys(v);
  if (keys.length !== 1) {
    return false;
  }
  if (keys[0] === 'Default') {
    return typeof v.Default === 'number';
  }
  if (keys[0] === 'SelfChosen') {
    return typeof v.SelfChosen === 'string';
  }
  return false;
}

function isNarration(value: unknown): value is Narration {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.era_sentence === 'string' &&
    typeof v.dynamics_sentence === 'string' &&
    typeof v.events_sentence === 'string'
  );
}

function isDigest(value: unknown): value is Digest {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.period === 'string' &&
    isEra(v.era) &&
    isPopulationLabel(v.population_label) &&
    isNarration(v.narration) &&
    Array.isArray(v.highlighted_events) &&
    v.highlighted_events.every(isChronicleEvent)
  );
}

function isChronicleEventsResponse(value: unknown): value is ChronicleEventsResponse {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.world_id === 'number' &&
    typeof v.region_id === 'number' &&
    typeof v.captured_tick === 'number' &&
    Array.isArray(v.events) &&
    v.events.every(isChronicleEvent)
  );
}

function isChronicleEraResponse(value: unknown): value is ChronicleEraResponse {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const v = value as Record<string, unknown>;
  return (
    typeof v.world_id === 'number' &&
    typeof v.region_id === 'number' &&
    typeof v.captured_tick === 'number' &&
    isEra(v.era)
  );
}

async function fetchJson<T>(
  url: string,
  isValid: (value: unknown) => value is T,
): Promise<ApiResult<T>> {
  let res: Response;
  try {
    res = await fetch(url);
  } catch (e) {
    return { status: 'error', message: `network error: ${e}` };
  }
  if (res.status === 404) {
    return { status: 'empty' };
  }
  if (!res.ok) {
    return { status: 'error', message: `HTTP ${res.status}` };
  }
  let body: unknown;
  try {
    body = await res.json();
  } catch (e) {
    return { status: 'error', message: `invalid JSON response: ${e}` };
  }
  if (!isValid(body)) {
    return { status: 'error', message: 'response did not match the expected shape' };
  }
  return { status: 'ok', data: body };
}

export function fetchWorldStatus(apiBase: string, worldId: string): Promise<ApiResult<WorldStatus>> {
  return fetchJson(`${apiBase}/worlds/${encodeURIComponent(worldId)}/status`, isWorldStatus);
}

export async function fetchClockHistory(
  apiBase: string,
  worldId: string,
  limit = 20,
): Promise<ApiResult<ClockHistoryEntry[]>> {
  const result = await fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/clock/history?limit=${limit}`,
    isClockHistoryResponse,
  );
  if (result.status !== 'ok') {
    return result;
  }
  if (result.data.data.length === 0) {
    return { status: 'empty' };
  }
  return { status: 'ok', data: result.data.data };
}

function isLatestTick(value: unknown): value is { tick: number } {
  return typeof value === 'object' && value !== null && typeof (value as Record<string, unknown>).tick === 'number';
}

export async function fetchLatestTick(
  apiBase: string,
  worldId: string,
  regionId: string,
): Promise<ApiResult<number>> {
  const result = await fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/replay/${encodeURIComponent(regionId)}/latest`,
    isLatestTick,
  );
  if (result.status !== 'ok') {
    return result;
  }
  return { status: 'ok', data: result.data.tick };
}

export function fetchReplaySnapshot(
  apiBase: string,
  worldId: string,
  regionId: string,
  tick: string,
): Promise<ApiResult<ReplaySnapshot>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/replay/${encodeURIComponent(regionId)}/${encodeURIComponent(tick)}`,
    isReplaySnapshot,
  );
}

export function fetchIndividualDetail(
  apiBase: string,
  worldId: string,
  regionId: string,
  tick: string,
  individualId: string,
): Promise<ApiResult<IndividualDetail>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/replay/${encodeURIComponent(regionId)}/${encodeURIComponent(tick)}/individuals/${encodeURIComponent(individualId)}`,
    isIndividualDetail,
  );
}

export function fetchWorldMap(apiBase: string, worldId: string): Promise<ApiResult<WorldMap>> {
  return fetchJson(`${apiBase}/worlds/${encodeURIComponent(worldId)}/map`, isWorldMap);
}

export function fetchTerrain(
  apiBase: string,
  worldId: string,
  regionId: string,
  seed: number,
): Promise<ApiResult<TerrainGrid>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/regions/${encodeURIComponent(regionId)}/terrain?seed=${seed}`,
    isTerrainGrid,
  );
}

export function fetchCognitiveSummary(
  apiBase: string,
  worldId: string,
  regionId: string,
  tick: string,
  individualId: string,
): Promise<ApiResult<CognitiveSummary>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/replay/${encodeURIComponent(regionId)}/${encodeURIComponent(tick)}/individuals/${encodeURIComponent(individualId)}/cognitive`,
    isCognitiveSummary,
  );
}

export function fetchChronicleEvents(
  apiBase: string,
  worldId: string,
  regionId: string,
): Promise<ApiResult<ChronicleEventsResponse>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/regions/${encodeURIComponent(regionId)}/chronicle/events`,
    isChronicleEventsResponse,
  );
}

export function fetchChronicleEra(
  apiBase: string,
  worldId: string,
  regionId: string,
): Promise<ApiResult<ChronicleEraResponse>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/regions/${encodeURIComponent(regionId)}/chronicle/era`,
    isChronicleEraResponse,
  );
}

export function fetchChronicleDigest(
  apiBase: string,
  worldId: string,
  regionId: string,
  period: DigestPeriodQuery,
): Promise<ApiResult<Digest>> {
  return fetchJson(
    `${apiBase}/worlds/${encodeURIComponent(worldId)}/regions/${encodeURIComponent(regionId)}/chronicle/digest?period=${encodeURIComponent(period)}`,
    isDigest,
  );
}
