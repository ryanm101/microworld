export type WorldStatus = {
  world_id: number;
  lifecycle: string;
};

export type ClockHistoryEntry = {
  id: number;
  authorized_tick: number;
};

export type ClockHistoryResponse = {
  data: ClockHistoryEntry[];
  next_cursor: number | null;
};

export type Position = {
  x: number;
  y: number;
};

export type IndividualSummary = {
  id: number;
  region: number;
  age_ticks: number;
  health: number;
  alive: boolean;
  generation: number;
  position: Position;
};

export type TerrainTile = {
  x: number;
  y: number;
  terrain: string;
  elevation: number;
};

export type TerrainGrid = {
  region_id: number;
  seed: number;
  size: number;
  tiles: TerrainTile[];
};

export type RegionMapSummary = {
  region_id: number;
  origin: Position;
  latest_tick: number;
  living_count: number;
  total_count: number;
  individuals: IndividualSummary[];
};

export type WorldMap = {
  world_id: number;
  regions: RegionMapSummary[];
};

export type ReplaySnapshot = {
  world_id: number;
  region_id: number;
  captured_tick: number;
  schema_version: number;
  population: IndividualSummary[] | null;
};

export type TraitSummary = {
  strength: number;
  endurance: number;
  movement_speed: number;
  sensory_acuity: number;
  curiosity: number;
  aggression: number;
  sociability: number;
  risk_tolerance: number;
  metabolic_efficiency: number;
  lifespan_ticks: number;
  fertility: number;
};

export type IndividualDetail = {
  id: number;
  region: number;
  alive: boolean;
  sex: string;
  age_ticks: number;
  health: number;
  hunger: number;
  thirst: number;
  energy: number;
  temperature: number;
  pain: number;
  carried_resources: number;
  position: Position;
  traits: TraitSummary;
  brain_architecture: string;
  generation: number;
  parent_a: number | null;
  parent_b: number | null;
};

export type ActionValueStats = {
  action_index: number;
  mean_abs: number;
  max_abs: number;
  min_abs: number;
};

export type CognitiveSummary = {
  architecture: string;
  /** Number of learned (state, action) entries for table-based
   * architectures (Tabular); `null` for architectures with no such
   * notion (dense weight matrices, or no learned state at all). */
  learned_entries: number | null;
  /** One entry per action with learned value data. Empty for Random
   * — never fabricated to look like there's something to show. */
  per_action: ActionValueStats[];
};

/** Discriminated union — every API call resolves to exactly one of these,
 * so consumers get type narrowing instead of checking multiple nullable
 * fields. */
export type ApiResult<T> =
  | { status: 'loading' }
  | { status: 'error'; message: string }
  | { status: 'empty' }
  | { status: 'ok'; data: T };
