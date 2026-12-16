import test from 'node:test';
import assert from 'node:assert/strict';

import { PresentationTracker } from '../src/content/presentation-tracker.js';

const on = (presenter = null) => ({ presenting: true, presenter });
const off = { presenting: false, presenter: null };

test('a presentation is reported once it stays, with the time it started', () => {
  const t = new PresentationTracker({ stableMs: 1000 });
  assert.equal(t.observe(off, 0), null, 'nobody presenting at first: nothing to say');
  assert.equal(t.observe(on('Ana'), 100), null);
  assert.equal(t.observe(on('Ana'), 600), null);
  assert.deepEqual(t.observe(on('Ana'), 1100), { presenting: true, presenter: 'Ana', at: 100 });
  assert.equal(t.observe(on('Ana'), 5000), null, 'no repeats');
  assert.deepEqual(t.current(), { presenting: true, presenter: 'Ana' });
  assert.equal(t.observe(off, 6000), null);
  assert.deepEqual(t.flush(7000), { presenting: false, presenter: null, at: 6000 });
});

test('flicker shorter than the debounce is ignored', () => {
  const t = new PresentationTracker({ stableMs: 1000 });
  t.observe(on('Ana'), 0);
  t.observe(off, 300);
  t.observe(on('Ana'), 500);
  assert.equal(t.flush(1400), null, 'restarted at 500');
  assert.deepEqual(t.flush(1500), { presenting: true, presenter: 'Ana', at: 500 });
  // A quick drop and return is no change at all.
  t.observe(off, 2000);
  assert.equal(t.observe(on('Ana'), 2200), null);
  assert.equal(t.flush(9000), null);
});

test('a new presenter or a late name is a change; reset forgets', () => {
  const t = new PresentationTracker({ stableMs: 0 });
  t.observe(on(null), 0);
  assert.deepEqual(t.flush(0), { presenting: true, presenter: null, at: 0 });
  t.observe(on('Ana'), 10);
  assert.deepEqual(t.flush(10), { presenting: true, presenter: 'Ana', at: 10 });
  t.reset();
  assert.deepEqual(t.current(), off);
  assert.equal(t.observe(undefined, 20), null, 'unreadable counts as nobody');
});
