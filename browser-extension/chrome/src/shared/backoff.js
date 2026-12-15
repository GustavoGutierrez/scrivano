// Reconnection delays for the native port. Pure function.

export const BACKOFF_BASE_MS = 1000;
export const BACKOFF_MAX_MS = 60000;

/**
 * Delay before reconnection attempt `attempt` (0-based): 1 s, 2 s, 4 s… up to 60 s,
 * with up to 20 % of jitter from `random` (a function returning [0, 1)).
 */
export function nextDelay(attempt, random = Math.random) {
  const n = Number.isInteger(attempt) && attempt > 0 ? Math.min(attempt, 16) : 0;
  const base = Math.min(BACKOFF_MAX_MS, BACKOFF_BASE_MS * 2 ** n);
  const jitter = base * 0.2 * Math.min(Math.max(random(), 0), 1);
  return Math.min(BACKOFF_MAX_MS, Math.round(base - jitter));
}
