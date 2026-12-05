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

// --- Chronicle (SPEC-discovery-and-chronicle.md, News tab) ---
//
// `chronicle::Era`/`chronicle::DeathCause` are plain (no-field) Rust enums,
// which `#[derive(Serialize)]` renders as a bare JSON string of the variant
// name — confirmed against `applications/observatory-api/src/chronicle.rs`'s
// own test assertion `body["era"] == "OpportunisticToolUse"`.
export type Era = 'NoToolUse' | 'OpportunisticToolUse' | 'RegularToolUse';

export type DeathCause =
  | 'Starvation'
  | 'Exhaustion'
  | 'Injury'
  | 'Predation'
  | 'Dehydration'
  | 'OldAge'
  | 'Unknown';

// `chronicle::LeadershipChangeReason` — a plain (no-field) Rust enum,
// same bare-string serialization as `Era`/`DeathCause`.
export type LeadershipChangeReason = 'FirstElection' | 'Rebellion' | 'Succession' | 'TermCompleted';

// `chronicle::Event` is a data-carrying Rust enum, which
// `#[derive(Serialize)]` renders as an externally-tagged
// `{ "VariantName": { ...fields } }` object (confirmed against
// `chronicle.rs`'s own test: `events[i].get("CraftedObject")`,
// `events[i].get("ToolAssistedHuntSucceeded")`).
export type ChronicleEvent =
  | { ToolAssistedHuntSucceeded: { individual: number; tick: number } }
  | { ScavengedCarrion: { individual: number; tick: number } }
  | { CraftedObject: { individual: number; tick: number } }
  | { SignalOutcomeAssociationLearned: { individual: number; tick: number } }
  | { SustainableHarvestObserved: { individual: number; tick: number } }
  | { IndividualDied: { individual: number; cause: DeathCause; tick: number } }
  | { EraTransitioned: { tick: number } }
  | { PopulationNamed: { tick: number } }
  | {
      LeadershipChanged: {
        previous: number | null;
        new: number | null;
        reason: LeadershipChangeReason;
        tick: number;
      };
    }
  | { IndividualMigrated: { individual: number; source_region: number; tick: number } }
  | { ContactResolved: { individual: number; friendly: boolean; tick: number } }
  | { BrainConverted: { individual: number; weights_transferred: boolean; tick: number } }
  | {
      MigrationEventTriggered: {
        source_region: number;
        destination_region: number;
        count: number;
        tick: number;
      };
    };

// `chronicle::PopulationLabel` is also externally tagged: `Default`
// carries a `RegionId`, which is itself a single-field newtype struct —
// serde's derive renders a newtype transparently as its inner value, so
// `Default` serializes as `{ "Default": <region number> }`, not
// `{ "Default": { "0": <number> } }`. `SelfChosen` carries a plain
// `String`. Confirmed against `chronicle.rs`'s own test assertion
// `body["population_label"]["SelfChosen"] == "S3-S7"`.
export type PopulationLabel = { Default: number } | { SelfChosen: string };

// `chronicle::Narration` (see `crates/chronicle/src/narrator.rs`): three
// independently meaningful plain-string fields, not one pre-joined blob.
export type Narration = {
  era_sentence: string;
  dynamics_sentence: string;
  events_sentence: string;
};

// `chronicle::SocialDynamics` (see `crates/chronicle/src/character.rs`):
// the raw numeric facts `narration.dynamics_sentence` is built from.
// `cooperation_rate`/`aggression_rate` are fractions in [0, 1] and are
// "not meaningful on their own when `total_interactions === 0`" — see
// that field's Rust doc comment — so a renderer must check
// `total_interactions` before treating a `0` rate as a real measurement.
// `resource_inequality` is a Gini coefficient (0 = perfectly equal,
// approaching 1 as one individual holds everything), always a real
// measurement regardless of `total_interactions`.
export type SocialDynamics = {
  cooperation_rate: number;
  aggression_rate: number;
  resource_inequality: number;
  total_interactions: number;
};

// `chronicle::Period` is a plain enum — same bare-string serialization as
// `Era` (confirmed: `chronicle.rs`'s test asserts `body["period"] == "Daily"`,
// the Rust variant spelling, even though the query param accepted to
// request it is lowercase `period=daily`).
export type DigestPeriod = 'Daily' | 'Weekly' | 'Monthly' | 'Yearly';

// The lowercase query-param spelling `GET .../chronicle/digest?period=...`
// documents and requires — case-sensitive, per
// `applications/observatory-api/src/chronicle.rs`'s `parse_period`.
export type DigestPeriodQuery = 'daily' | 'weekly' | 'monthly' | 'yearly';

// `chronicle::Digest`, returned directly (no envelope) by
// `GET .../chronicle/digest`.
export type Digest = {
  period: DigestPeriod;
  era: Era;
  population_label: PopulationLabel;
  // The raw numbers behind `narration.dynamics_sentence` — see
  // `SocialDynamics` above.
  dynamics: SocialDynamics;
  narration: Narration;
  highlighted_events: ChronicleEvent[];
};

// Envelope types `applications/observatory-api/src/chronicle.rs` wraps
// around the bare `chronicle::Event`/`chronicle::Era` types for the
// `events`/`era` endpoints (the `digest` endpoint has no such envelope —
// see `Digest` above).
export type ChronicleEventsResponse = {
  world_id: number;
  region_id: number;
  captured_tick: number;
  events: ChronicleEvent[];
};

export type ChronicleEraResponse = {
  world_id: number;
  region_id: number;
  captured_tick: number;
  era: Era;
};
