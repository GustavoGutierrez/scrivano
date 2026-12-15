// Debounces active-speaker readings: a change is reported only after the same reading
// stayed for `stableMs`, with the time it started. Pure (time is passed in).

export class SpeakerTracker {
  constructor({ stableMs = 400 } = {}) {
    this.stableMs = stableMs;
    this.current = undefined; // last reported name (null = nobody), undefined = none yet
    this.candidate = undefined;
    this.since = 0;
  }

  /** A reading at `now`; returns `{ name, at }` when a change becomes stable. */
  observe(name, now) {
    const value = name === undefined ? null : name;
    if (value === this.current) {
      this.candidate = undefined;
      return null;
    }
    if (value !== this.candidate) {
      this.candidate = value;
      this.since = now;
      return null;
    }
    return this.flush(now);
  }

  /** Call periodically: reports a candidate that became stable without new readings. */
  flush(now) {
    if (this.candidate === undefined || now - this.since < this.stableMs) return null;
    this.current = this.candidate;
    this.candidate = undefined;
    return { name: this.current, at: this.since };
  }

  reset() {
    this.current = undefined;
    this.candidate = undefined;
  }
}
