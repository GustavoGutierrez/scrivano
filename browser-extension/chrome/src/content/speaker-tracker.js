// Debounces active-speaker readings: a change of the set of people speaking is reported
// only after the same set stayed for `stableMs`, with the time it started. The same
// names in another order are the same set. Pure (time is passed in).

function keyOf(names) {
  return JSON.stringify([...names].sort());
}

export class SpeakerTracker {
  constructor({ stableMs = 400 } = {}) {
    this.stableMs = stableMs;
    this.currentKey = undefined; // key of the last reported set, undefined = none yet
    this.candidate = undefined; // { names, key }
    this.since = 0;
  }

  /**
   * A reading at `now` (names speaking; `undefined` counts as nobody); returns
   * `{ names, at }` when a change becomes stable.
   */
  observe(names, now) {
    const value = Array.isArray(names) ? names : [];
    const key = keyOf(value);
    if (key === this.currentKey) {
      this.candidate = undefined;
      return null;
    }
    if (!this.candidate || key !== this.candidate.key) {
      this.candidate = { names: value, key };
      this.since = now;
      return null;
    }
    return this.flush(now);
  }

  /** Call periodically: reports a candidate that became stable without new readings. */
  flush(now) {
    if (!this.candidate || now - this.since < this.stableMs) return null;
    const { names, key } = this.candidate;
    this.currentKey = key;
    this.candidate = undefined;
    return { names, at: this.since };
  }

  reset() {
    this.currentKey = undefined;
    this.candidate = undefined;
  }
}
