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

/** Discriminated union — every API call resolves to exactly one of these,
 * so consumers get type narrowing instead of checking multiple nullable
 * fields. */
export type ApiResult<T> =
  | { status: 'loading' }
  | { status: 'error'; message: string }
  | { status: 'empty' }
  | { status: 'ok'; data: T };
