// Optional moment_marked / presentation_changed messages (mirrors the Rust crate).
import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildMomentMarked,
  buildPresentationChanged,
  FEATURE_MOMENT_MARKED,
  FEATURE_PRESENTATION_CHANGED,
  isValidOutgoing,
  LIMITS,
  MOMENT_KINDS,
  momentMessage,
  presentationMessage,
  PROTOCOL_VERSION,
} from '../src/shared/protocol.js';

const CODE = 'abc-defg-hij';
const NOW = 1765800000000;

test('moment marks: kinds, validation and feature gate', () => {
  assert.equal(FEATURE_MOMENT_MARKED, 'moment_marked');
  assert.deepEqual(MOMENT_KINDS, ['none', 'decision', 'task', 'important']);
  const mark = buildMomentMarked(CODE, NOW, 'decision');
  assert.deepEqual(mark, {
    protocol_version: PROTOCOL_VERSION,
    type: 'moment_marked',
    meet_code: CODE,
    at_ms: NOW,
    kind: 'decision',
  });
  assert.ok(isValidOutgoing(mark));
  for (const kind of MOMENT_KINDS) assert.ok(isValidOutgoing(buildMomentMarked(CODE, NOW, kind)));
  assert.equal(buildMomentMarked(CODE, NOW, 'urgent'), null);
  assert.equal(buildMomentMarked('nope', NOW, 'none'), null);
  assert.equal(buildMomentMarked(CODE, 0, 'none'), null);
  assert.ok(!isValidOutgoing({ ...mark, kind: 'urgent' }));
  assert.ok(!isValidOutgoing({ ...mark, label: 'x' }));
  assert.ok(!isValidOutgoing({ ...mark, at_ms: -1 }));
  assert.deepEqual(momentMessage(CODE, NOW, 'task', [FEATURE_MOMENT_MARKED]), buildMomentMarked(CODE, NOW, 'task'));
  for (const old of [[], undefined, ['speakers_changed']]) {
    assert.equal(momentMessage(CODE, NOW, 'task', old), null);
  }
});

test('presentation changes: presenter, unknown presenter, nobody', () => {
  assert.equal(FEATURE_PRESENTATION_CHANGED, 'presentation_changed');
  const ana = buildPresentationChanged(CODE, NOW, true, '  Ana  ');
  assert.deepEqual(ana, {
    protocol_version: PROTOCOL_VERSION,
    type: 'presentation_changed',
    meet_code: CODE,
    at_ms: NOW,
    presenting: true,
    presenter: 'Ana',
  });
  assert.ok(isValidOutgoing(ana));
  const unknown = buildPresentationChanged(CODE, NOW, true, null);
  assert.equal(unknown.presenter, null);
  assert.ok(isValidOutgoing(unknown));
  // Nobody presenting never carries a name.
  const stop = buildPresentationChanged(CODE, NOW, false, 'Ana');
  assert.equal(stop.presenter, null);
  assert.ok(isValidOutgoing(stop));
  assert.ok(!isValidOutgoing({ ...stop, presenter: 'Ana' }));
  assert.ok(!isValidOutgoing({ ...ana, presenting: 'yes' }));
  assert.ok(!isValidOutgoing({ ...ana, presenter: 'x'.repeat(LIMITS.name + 1) }));
  assert.equal(buildPresentationChanged(CODE, NOW, true, 'x'.repeat(500)).presenter.length, LIMITS.name);
  assert.equal(buildPresentationChanged('nope', NOW, true, 'Ana'), null);
  assert.deepEqual(
    presentationMessage(CODE, NOW, true, 'Ana', [FEATURE_PRESENTATION_CHANGED]),
    ana,
  );
  assert.equal(presentationMessage(CODE, NOW, true, 'Ana', []), null);
});
