import test from 'node:test';
import assert from 'node:assert/strict';

import { BACKOFF_MAX_MS, nextDelay } from '../src/shared/backoff.js';
import { SpeakerTracker } from '../src/content/speaker-tracker.js';

test('backoff doubles up to a cap, with bounded jitter', () => {
  const none = () => 0;
  assert.deepEqual([0, 1, 2, 3].map((n) => nextDelay(n, none)), [1000, 2000, 4000, 8000]);
  assert.equal(nextDelay(10, none), BACKOFF_MAX_MS);
  assert.equal(nextDelay(1000, none), BACKOFF_MAX_MS);
  assert.equal(nextDelay(-3, none), 1000);
  assert.equal(nextDelay(0, () => 0.999), 800);
  assert.equal(nextDelay(0, () => 7), 800, 'random is clamped');
});

test('speaker changes are reported once stable, with their start time', () => {
  const tracker = new SpeakerTracker({ stableMs: 400 });
  assert.equal(tracker.observe('Ana', 0), null);
  assert.equal(tracker.observe('Ana', 200), null);
  assert.deepEqual(tracker.observe('Ana', 450), { name: 'Ana', at: 0 });
  assert.equal(tracker.observe('Ana', 900), null, 'same speaker is not repeated');
  // A blip shorter than stableMs is ignored.
  assert.equal(tracker.observe('Bob', 1000), null);
  assert.equal(tracker.observe('Ana', 1100), null);
  assert.equal(tracker.flush(2000), null);
  // Silence is a change too.
  assert.equal(tracker.observe(null, 3000), null);
  assert.deepEqual(tracker.flush(3500), { name: null, at: 3000 });
});

test('flush reports a stable candidate without new readings and reset forgets', () => {
  const tracker = new SpeakerTracker({ stableMs: 400 });
  tracker.observe('Ana', 0);
  assert.equal(tracker.flush(100), null);
  assert.deepEqual(tracker.flush(400), { name: 'Ana', at: 0 });
  tracker.reset();
  tracker.observe('Ana', 1000);
  assert.deepEqual(tracker.flush(1500), { name: 'Ana', at: 1000 });
});
