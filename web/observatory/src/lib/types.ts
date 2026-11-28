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

export type IndividualSummary = {
  id: number;
  region: number;
  age_ticks: number;
  health: number;
  alive: boolean;
  generation: number;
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
  traits: TraitSummary;
  brain_architecture: string;
  generation: number;
  parent_a: number | null;
  parent_b: number | null;
};

/** Discriminated union — every API call resolves to exactly one of these,
 * so consumers get type narrowing instead of checking multiple nullable
 * fields. */
export type ApiResult<T> =
  | { status: 'loading' }
  | { status: 'error'; message: string }
  | { status: 'empty' }
  | { status: 'ok'; data: T };
