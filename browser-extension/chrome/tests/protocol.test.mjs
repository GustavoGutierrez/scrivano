import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildGetStatus,
  buildHello,
  buildMeetingEnded,
  buildMeetingStarted,
  buildParticipants,
  buildConsentNoticeSent,
  buildSelfIdentified,
  consentNoticeMessage,
  FEATURE_CONSENT_NOTICE_SENT,
  buildSpeakerChanged,
  buildSpeakersChanged,
  cleanFeatures,
  cleanSince,
  cleanNames,
  FEATURE_SELF_IDENTIFIED,
  FEATURE_SPEAKERS_CHANGED,
  selfMessage,
  speakerMessage,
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
    features: [],
  });
});

test('speaker sets and your own name have their own messages', () => {
  const set = buildSpeakersChanged(CODE, [' Ana ', 'Luis', 'Ana', ''], NOW);
  assert.deepEqual(set, {
    protocol_version: 1,
    type: 'speakers_changed',
    meet_code: CODE,
    names: ['Ana', 'Luis'],
    at: NOW,
  });
  assert.ok(isValidOutgoing(set));
  const nobody = buildSpeakersChanged(CODE, [], NOW);
  assert.deepEqual(nobody.names, []);
  assert.ok(isValidOutgoing(nobody));
  const many = Array.from({ length: LIMITS.activeSpeakers + 3 }, (_, i) => `P${i}`);
  assert.equal(buildSpeakersChanged(CODE, many, NOW).names.length, LIMITS.activeSpeakers);
  assert.equal(buildSpeakersChanged('bad', [], NOW), null);
  assert.equal(buildSpeakersChanged(CODE, [], 0), null);
  assert.equal(isValidOutgoing({ ...set, names: ['Ana', 'Ana\n'] }), false);
  assert.equal(isValidOutgoing({ ...set, names: many }), false);
  assert.equal(isValidOutgoing({ ...set, names: 'Ana' }), false);

  const me = buildSelfIdentified(CODE, '  Gus ');
  assert.deepEqual(me, { protocol_version: 1, type: 'self_identified', meet_code: CODE, name: 'Gus' });
  assert.ok(isValidOutgoing(me));
  assert.equal(buildSelfIdentified(CODE, '  '), null);
  assert.equal(buildSelfIdentified('x', 'Gus'), null);
  assert.equal(isValidOutgoing({ ...me, name: null }), false);
  assert.equal(isValidOutgoing({ ...me, extra: 1 }), false);
});

test('new messages only go to an app that advertised them', () => {
  const both = [FEATURE_SELF_IDENTIFIED, FEATURE_SPEAKERS_CHANGED];
  // App 2.2.1+: the whole set, and your name.
  assert.equal(speakerMessage(CODE, ['Ana', 'Luis'], NOW, both).type, 'speakers_changed');
  assert.equal(selfMessage(CODE, 'Gus', both).type, 'self_identified');
  // App 2.2.0 (no features): the legacy single speaker (first name), no self message.
  for (const old of [[], undefined, null, ['something_else']]) {
    assert.deepEqual(speakerMessage(CODE, ['Ana', 'Luis'], NOW, old), buildSpeakerChanged(CODE, 'Ana', NOW));
    assert.deepEqual(speakerMessage(CODE, [], NOW, old), buildSpeakerChanged(CODE, null, NOW));
    assert.equal(selfMessage(CODE, 'Gus', old), null);
  }
});

test('features from the host are sanitised', () => {
  assert.deepEqual(cleanFeatures(['speakers_changed', 7, '', 'x'.repeat(40), 'self_identified']), [
    'speakers_changed',
    'self_identified',
  ]);
  assert.deepEqual(cleanFeatures(undefined), []);
  assert.deepEqual(cleanFeatures('speakers_changed'), []);
  assert.equal(cleanFeatures(Array.from({ length: 50 }, (_, i) => `f${i}`)).length, 16);
});

test('the consent notice proof has its own optional message', () => {
  const sent = buildConsentNoticeSent(CODE, [' Ana ', 'Luis', 'Ana', ''], NOW);
  assert.deepEqual(sent, {
    protocol_version: 1,
    type: 'consent_notice_sent',
    meet_code: CODE,
    sent_at: NOW,
    participants: ['Ana', 'Luis'],
  });
  assert.ok(isValidOutgoing(sent));
  assert.ok(isValidOutgoing(buildConsentNoticeSent(CODE, [], NOW)), 'alone in the call');
  const many = Array.from({ length: LIMITS.participants + 5 }, (_, i) => `P${i}`);
  assert.equal(buildConsentNoticeSent(CODE, many, NOW).participants.length, LIMITS.participants);
  assert.equal(buildConsentNoticeSent('bad', [], NOW), null);
  assert.equal(buildConsentNoticeSent(CODE, [], 0), null);
  for (const bad of [
    { ...sent, participants: many },
    { ...sent, participants: ['Ana\n'] },
    { ...sent, participants: 'Ana' },
    { ...sent, sent_at: '1' },
    { ...sent, extra: 1 },
    { ...sent, meet_code: 'nope' },
  ]) {
    assert.equal(isValidOutgoing(bad), false, JSON.stringify(bad));
  }
  // Only for an app that advertised it.
  assert.equal(FEATURE_CONSENT_NOTICE_SENT, 'consent_notice_sent');
  assert.deepEqual(consentNoticeMessage(CODE, ['Ana'], NOW, [FEATURE_CONSENT_NOTICE_SENT]), buildConsentNoticeSent(CODE, ['Ana'], NOW));
  for (const old of [[], undefined, [FEATURE_SELF_IDENTIFIED, FEATURE_SPEAKERS_CHANGED]]) {
    assert.equal(consentNoticeMessage(CODE, ['Ana'], NOW, old), null);
  }
});

test('the recording origin of a status is a safe positive timestamp or null', () => {
  assert.equal(cleanSince(1_765_800_000_000), 1_765_800_000_000);
  for (const bad of [undefined, null, 0, -1, 1.5, '1765800000000', Number.MAX_SAFE_INTEGER + 2, NaN]) {
    assert.equal(cleanSince(bad), null, String(bad));
  }
});
