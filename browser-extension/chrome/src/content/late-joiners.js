// People who join the call after the recording notice. Colombian habeas data asks that
// everyone recorded is told; whoever joins after the notice never saw it, so the notice
// comes back naming them. Pure (no chrome.*, no DOM, time passed in) for `node --test`.

/** Quiet window: joins closer than this produce one notice. */
export const LATE_JOIN_QUIET_MS = 15000;

/** Names shown before "and N more". */
export const MAX_SHOWN_NAMES = 3;

function cleanSet(names) {
  const out = [];
  for (const raw of Array.isArray(names) ? names : []) {
    const name = typeof raw === 'string' ? raw.trim() : '';
    if (name && !out.includes(name)) out.push(name);
  }
  return out;
}

/**
 * Tracks the people who were told about the recording (the baseline) and reports the
 * ones who joined later, once nobody new has joined for `quietMs`.
 *
 * - No baseline (notice never sent nor dismissed): nothing is reported.
 * - People in the baseline who leave and rejoin are not new.
 * - A report names everyone present who is not in the baseline, including people named
 *   by an earlier report that was neither sent nor dismissed.
 */
export class LateJoinerTracker {
  constructor({ quietMs = LATE_JOIN_QUIET_MS } = {}) {
    this.quietMs = quietMs;
    this.reset();
  }

  /** Forgets everything (a new recording or meeting). */
  reset() {
    this.baseline = null;
    this.announced = new Set();
    this.pending = new Set();
    this.lastJoinAt = 0;
  }

  hasBaseline() {
    return this.baseline !== null;
  }

  /**
   * The notice was sent (or dismissed) with `names` in the call: they were told. Adds to
   * the people told before (who may have left since).
   */
  setBaseline(names) {
    if (this.baseline === null) this.baseline = new Set();
    for (const name of cleanSet(names)) this.baseline.add(name);
    this.announced.clear();
    this.pending.clear();
  }

  /**
   * Current participants at `now` (ms). Returns the names to show in a new notice when
   * the joins went quiet, else `null`.
   */
  observe(names, now) {
    if (this.baseline === null) return null;
    const present = cleanSet(names);
    for (const name of present) {
      if (this.baseline.has(name) || this.announced.has(name) || this.pending.has(name)) continue;
      this.pending.add(name);
      this.lastJoinAt = now;
    }
    if (!this.pending.size || now - this.lastJoinAt < this.quietMs) return null;
    const stillHere = present.some((name) => this.pending.has(name));
    for (const name of this.pending) this.announced.add(name);
    this.pending.clear();
    if (!stillHere) return null;
    return present.filter((name) => !this.baseline.has(name));
  }
}

/**
 * "Ana", "Ana and Luis", "Ana, Luis and Marta", "Ana, Luis, Marta and 2 more".
 * `msg(key, substitutions)` gives the localized joins: `NOTICE_NAMES_AND` ($1 and $2) and
 * `NOTICE_NAMES_MORE` ($1 and $2 more).
 */
export function formatJoinerNames(names, msg, max = MAX_SHOWN_NAMES) {
  const list = cleanSet(names);
  if (list.length <= 1) return list[0] || '';
  if (list.length > max) {
    return msg('NOTICE_NAMES_MORE', [list.slice(0, max).join(', '), String(list.length - max)]);
  }
  return msg('NOTICE_NAMES_AND', [list.slice(0, -1).join(', '), list[list.length - 1]]);
}
