// Debounces readings of Meet's screen sharing: a change (someone starts presenting, the
// presenter changes, nobody presents any more) is reported only after it stayed for
// `stableMs`, with the time it started. Pure (time is passed in).

const NOBODY = Object.freeze({ presenting: false, presenter: null });

function normalize(reading) {
  if (!reading || !reading.presenting) return NOBODY;
  const name = typeof reading.presenter === 'string' && reading.presenter.trim() ? reading.presenter.trim() : null;
  return { presenting: true, presenter: name };
}

function keyOf(state) {
  return JSON.stringify([state.presenting, state.presenter]);
}

export class PresentationTracker {
  constructor({ stableMs = 1500 } = {}) {
    this.stableMs = stableMs;
    this.reset();
  }

  /** Forgets everything (new meeting): nobody presents. */
  reset() {
    this.state = NOBODY;
    this.candidate = null;
    this.since = 0;
  }

  /** Last reported state. */
  current() {
    return { ...this.state };
  }

  /** A reading at `now` (`undefined`/`null`: nobody); `{presenting, presenter, at}` on a stable change. */
  observe(reading, now) {
    const next = normalize(reading);
    const key = keyOf(next);
    if (key === keyOf(this.state)) {
      this.candidate = null;
      return null;
    }
    if (!this.candidate || this.candidate.key !== key) {
      this.candidate = { state: next, key };
      this.since = now;
      return null;
    }
    return this.flush(now);
  }

  /** Reports a candidate that became stable without new readings. */
  flush(now) {
    if (!this.candidate || now - this.since < this.stableMs) return null;
    this.state = this.candidate.state;
    this.candidate = null;
    return { ...this.state, at: this.since };
  }
}
