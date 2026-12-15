import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildGetStatus,
  buildHello,
  buildMeetingEnded,
  buildMeetingStarted,
  buildParticipants,
  buildSpeakerChanged,
  cleanNames,
  cleanText,
  isValidOutgoing,
  LIMITS,
  offlineStatus,
  PROTOCOL_VERSION,
} from '../src/shared/protocol.js';

const CODE = 'abc-defg-hij';
const NOW = 1765800000000;

test('builders produce tagged, versioned, valid messages', () => {
  const messages = [
    buildHello('0.1.0'),
    buildGetStatus(),
    buildMeetingStarted({ meetCode: CODE, title: ' Weekly  sync ', startedAt: NOW }),
    buildParticipants(CODE, ['Ana', 'Bob']),
    buildSpeakerChanged(CODE, 'Ana', NOW),
    buildSpeakerChanged(CODE, null, NOW),
    buildMeetingEnded(CODE, NOW),
  ];
  for (const message of messages) {
    assert.ok(message, 'built');
    assert.equal(message.protocol_version, PROTOCOL_VERSION);
    assert.ok(isValidOutgoing(message), JSON.stringify(message));
  }
  assert.deepEqual(messages[2], {
    protocol_version: 1,
    type: 'meeting_started',
    meet_code: CODE,
    title: 'Weekly sync',
    url: 'https://meet.google.com/abc-defg-hij',
    started_at: NOW,
  });
  assert.deepEqual(messages[5], {
    protocol_version: 1,
    type: 'speaker_changed',
    meet_code: CODE,
    name: null,
    at: NOW,
  });
});

test('invalid input gives null instead of a malformed message', () => {
  assert.equal(buildMeetingStarted({ meetCode: 'bad', startedAt: NOW }), null);
  assert.equal(buildMeetingStarted({ meetCode: CODE, startedAt: 0 }), null);
  assert.equal(buildMeetingStarted({ meetCode: CODE, startedAt: 1.5 }), null);
  assert.equal(buildSpeakerChanged(CODE, 'Ana', -1), null);
  assert.equal(buildMeetingEnded('x', NOW), null);
  assert.equal(buildParticipants('x', []), null);
  assert.equal(buildHello(''), null);
});

test('text is cleaned and bounded in code points like the Rust side', () => {
  assert.equal(cleanText('  Ana\u0000\nPérez \u001b ', 100), 'Ana Pérez');
  assert.equal(cleanText('   ', 100), null);
  assert.equal(cleanText(7, 100), null);
  const long = '😀'.repeat(LIMITS.name + 5);
  assert.equal(Array.from(cleanText(long, LIMITS.name)).length, LIMITS.name);
  const title = buildMeetingStarted({ meetCode: CODE, title: 'x'.repeat(500), startedAt: NOW });
  assert.equal(title.title.length, LIMITS.title);
});

test('participant lists are deduplicated and capped', () => {
  assert.deepEqual(cleanNames([' Ana ', 'Ana', '', null, 'Bob']), ['Ana', 'Bob']);
  const many = Array.from({ length: LIMITS.participants + 10 }, (_, i) => `P${i}`);
  assert.equal(cleanNames(many).length, LIMITS.participants);
  assert.deepEqual(cleanNames('nope'), []);
});

test('the service worker refuses anything else', () => {
  const ok = buildSpeakerChanged(CODE, 'Ana', NOW);
  for (const bad of [
    null,
    [],
    'text',
    { ...ok, protocol_version: 2 },
    { ...ok, type: 'launch' },
    { ...ok, extra: 1 },
    { ...ok, name: 'Ana\n' },
    { ...ok, name: 'x'.repeat(LIMITS.name + 1) },
    { ...ok, meet_code: 'ABC-defg-hij' },
    { ...ok, at: '1' },
    { ...buildMeetingStarted({ meetCode: CODE, startedAt: NOW }), url: 'https://evil.example/' },
    { ...buildParticipants(CODE, []), names: [''] },
  ]) {
    assert.equal(isValidOutgoing(bad), false, JSON.stringify(bad));
  }
});

test('offline status mirrors the host reply', () => {
  assert.deepEqual(offlineStatus('app_not_running'), {
    app_running: false,
    recording: false,
    auto_record_enabled: false,
    reason: 'app_not_running',
  });
});
