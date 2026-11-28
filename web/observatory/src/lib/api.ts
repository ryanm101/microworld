import type { ApiResult, ClockHistoryEntry, ClockHistoryResponse, WorldStatus } from './types';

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
