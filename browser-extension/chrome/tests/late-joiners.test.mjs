// late-joiners.js: people who join after the recording notice was sent (or dismissed)
// are reported once, after a quiet window, so the notice can name them.
import test from 'node:test';
import assert from 'node:assert/strict';

import { formatJoinerNames, LateJoinerTracker, LATE_JOIN_QUIET_MS } from '../src/content/late-joiners.js';

const QUIET = 1000;

test('nothing is reported before there is a baseline', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  assert.equal(tracker.hasBaseline(), false);
  assert.equal(tracker.observe(['Ana', 'Luis'], 0), null);
  assert.equal(tracker.observe(['Ana', 'Luis'], 10 * QUIET), null);
});

test('a late joiner is reported once the joins go quiet', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  assert.equal(tracker.observe(['Ana'], 0), null);
  assert.equal(tracker.observe(['Ana', 'Luis'], 100), null, 'debounced');
  assert.equal(tracker.observe(['Ana', 'Luis'], 100 + QUIET - 1), null);
  assert.deepEqual(tracker.observe(['Ana', 'Luis'], 100 + QUIET), ['Luis']);
  // Reported once.
  assert.equal(tracker.observe(['Ana', 'Luis'], 100 + 5 * QUIET), null);
});

test('several joiners within the window give one report', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  tracker.observe(['Ana', 'Luis'], 0);
  tracker.observe(['Ana', 'Luis', 'Marta'], 600);
  // The window restarts with every new name.
  assert.equal(tracker.observe(['Ana', 'Luis', 'Marta'], 1200), null);
  assert.deepEqual(tracker.observe(['Ana', 'Luis', 'Marta'], 1600), ['Luis', 'Marta']);
});

test('a joiner who left before the window ended is not reported', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  tracker.observe(['Ana', 'Luis'], 0);
  assert.equal(tracker.observe(['Ana'], QUIET + 1), null);
  assert.equal(tracker.observe(['Ana'], 5 * QUIET), null);
});

test('people in the baseline who leave and come back are not new', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana', 'Luis']);
  tracker.observe(['Ana'], 0);
  tracker.observe(['Ana', 'Luis'], 100);
  assert.equal(tracker.observe(['Ana', 'Luis'], 100 + 2 * QUIET), null);
});

test('a later joiner is reported with the earlier ones nobody told yet', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  tracker.observe(['Ana', 'Luis'], 0);
  assert.deepEqual(tracker.observe(['Ana', 'Luis'], QUIET), ['Luis']);
  // Luis was named but the notice was neither sent nor dismissed; Marta joins.
  tracker.observe(['Ana', 'Luis', 'Marta'], 2 * QUIET);
  assert.deepEqual(tracker.observe(['Ana', 'Luis', 'Marta'], 3 * QUIET), ['Luis', 'Marta']);
});

test('a new baseline (notice sent or dismissed again) adds to the people already told', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  tracker.observe(['Ana', 'Luis'], 0);
  assert.deepEqual(tracker.observe(['Ana', 'Luis'], QUIET), ['Luis']);
  tracker.setBaseline(['Luis']); // Ana left before the second notice: still told.
  tracker.observe(['Ana', 'Luis'], 2 * QUIET);
  assert.equal(tracker.observe(['Ana', 'Luis'], 4 * QUIET), null);
});

test('reset forgets the baseline (new recording or meeting)', () => {
  const tracker = new LateJoinerTracker({ quietMs: QUIET });
  tracker.setBaseline(['Ana']);
  tracker.observe(['Ana', 'Luis'], 0);
  tracker.reset();
  assert.equal(tracker.hasBaseline(), false);
  assert.equal(tracker.observe(['Ana', 'Luis'], 5 * QUIET), null);
});

test('blank and repeated names are ignored and the default window is 15 s', () => {
  assert.equal(LATE_JOIN_QUIET_MS, 15000);
  const tracker = new LateJoinerTracker();
  tracker.setBaseline([' Ana ', '', null]);
  tracker.observe(['Ana', ' ', 'Luis', 'Luis'], 0);
  assert.equal(tracker.observe(['Ana', 'Luis'], 14999), null);
  assert.deepEqual(tracker.observe(['Ana', 'Luis'], 15000), ['Luis']);
  assert.equal(tracker.observe('nope', 20000), null);
});

test('joiner names are joined and long lists are cut', () => {
  const msg = (key, subs) => {
    if (key === 'NOTICE_NAMES_AND') return `${subs[0]} and ${subs[1]}`;
    if (key === 'NOTICE_NAMES_MORE') return `${subs[0]} and ${subs[1]} more`;
    throw new Error(key);
  };
  assert.equal(formatJoinerNames(['Ana'], msg), 'Ana');
  assert.equal(formatJoinerNames(['Ana', 'Luis'], msg), 'Ana and Luis');
  assert.equal(formatJoinerNames(['Ana', 'Luis', 'Marta'], msg), 'Ana, Luis and Marta');
  assert.equal(formatJoinerNames(['A', 'B', 'C', 'D', 'E'], msg), 'A, B, C and 2 more');
  assert.equal(formatJoinerNames(['A', 'B', 'C', 'D'], msg, 2), 'A, B and 2 more');
  assert.equal(formatJoinerNames([], msg), '');
});
