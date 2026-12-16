// Protocol v1 between the extension and Scrivano (mirrors
// crates/scrivano-bridge-protocol). Builders never throw: invalid input gives `null`, so
// nothing malformed is ever posted to the native host. Pure functions.

import { isMeetCode, meetUrl, MEET_URL_PREFIX } from './meet-code.js';

export const PROTOCOL_VERSION = 1;
export const HOST_NAME = 'com.scrivano.bridge';
export const EXTENSION_ID = 'fengdkpabpjfamabjklednejcjoabhaa';

export const LIMITS = Object.freeze({
  extensionVersion: 32,
  title: 200,
  url: 512,
  name: 100,
  participants: 250,
  activeSpeakers: 16,
  features: 16,
  feature: 32,
});

// Optional messages, sent only to an app whose last `status` listed them in `features`
// (older apps reject unknown message types). Mirrors SUPPORTED_FEATURES in Rust.
export const FEATURE_SELF_IDENTIFIED = 'self_identified';
export const FEATURE_SPEAKERS_CHANGED = 'speakers_changed';
export const FEATURE_CONSENT_NOTICE_SENT = 'consent_notice_sent';
export const FEATURE_MOMENT_MARKED = 'moment_marked';
export const FEATURE_PRESENTATION_CHANGED = 'presentation_changed';

/** Kinds of a marked moment (MomentKind in Rust). */
export const MOMENT_KINDS = Object.freeze(['none', 'decision', 'task', 'important']);

const MAX_TIMESTAMP_MS = Number.MAX_SAFE_INTEGER;
// Unicode "Cc" (what Rust's char::is_control rejects).
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/g;

/**
 * Trimmed text with control characters turned into spaces, cut to `max` code points
 * (Rust counts chars, i.e. code points). Empty or non-string input gives `null`.
 */
export function cleanText(value, max) {
  if (typeof value !== 'string') return null;
  const text = value.replace(CONTROL_RE, ' ').replace(/\s+/g, ' ').trim();
  if (!text) return null;
  const points = Array.from(text);
  return points.length > max ? points.slice(0, max).join('').trim() : text;
}

function timestamp(ms) {
  return Number.isSafeInteger(ms) && ms > 0 && ms <= MAX_TIMESTAMP_MS ? ms : null;
}

function envelope(type, fields) {
  return { protocol_version: PROTOCOL_VERSION, type, ...fields };
}

export function buildHello(extensionVersion) {
  const version = cleanText(extensionVersion, LIMITS.extensionVersion);
  return version ? envelope('hello', { extension_version: version }) : null;
}

export function buildGetStatus() {
  return envelope('get_status', {});
}

export function buildMeetingStarted({ meetCode, title, startedAt }) {
  const at = timestamp(startedAt);
  if (!isMeetCode(meetCode) || at === null) return null;
  return envelope('meeting_started', {
    meet_code: meetCode,
    title: cleanText(title, LIMITS.title),
    url: meetUrl(meetCode),
    started_at: at,
  });
}

/** Unique, cleaned names (at most `max`, LIMITS.participants by default). */
export function cleanNames(names, max = LIMITS.participants) {
  const seen = new Set();
  const out = [];
  for (const raw of Array.isArray(names) ? names : []) {
    const name = cleanText(raw, LIMITS.name);
    if (name && !seen.has(name)) {
      seen.add(name);
      out.push(name);
      if (out.length >= max) break;
    }
  }
  return out;
}

export function buildParticipants(meetCode, names) {
  if (!isMeetCode(meetCode)) return null;
  return envelope('participants', { meet_code: meetCode, names: cleanNames(names) });
}

/** `name: null` means nobody is speaking. */
export function buildSpeakerChanged(meetCode, name, at) {
  const ms = timestamp(at);
  if (!isMeetCode(meetCode) || ms === null) return null;
  return envelope('speaker_changed', {
    meet_code: meetCode,
    name: name === null ? null : cleanText(name, LIMITS.name),
    at: ms,
  });
}

/** Everyone speaking now; an empty list means nobody. Needs FEATURE_SPEAKERS_CHANGED. */
export function buildSpeakersChanged(meetCode, names, at) {
  const ms = timestamp(at);
  if (!isMeetCode(meetCode) || ms === null) return null;
  return envelope('speakers_changed', {
    meet_code: meetCode,
    names: cleanNames(names, LIMITS.activeSpeakers),
    at: ms,
  });
}

/** Your own name in the call. Needs FEATURE_SELF_IDENTIFIED. */
export function buildSelfIdentified(meetCode, name) {
  const clean = cleanText(name, LIMITS.name);
  if (!isMeetCode(meetCode) || !clean) return null;
  return envelope('self_identified', { meet_code: meetCode, name: clean });
}

/**
 * The recording notice was sent in the meeting chat at `sentAt`, with `names` (the other
 * participants, not you) in the call. Needs FEATURE_CONSENT_NOTICE_SENT.
 */
export function buildConsentNoticeSent(meetCode, names, sentAt) {
  const ms = timestamp(sentAt);
  if (!isMeetCode(meetCode) || ms === null) return null;
  return envelope('consent_notice_sent', {
    meet_code: meetCode,
    sent_at: ms,
    participants: cleanNames(names),
  });
}

/** The person marked this moment at `atMs`, with a kind. Needs FEATURE_MOMENT_MARKED. */
export function buildMomentMarked(meetCode, atMs, kind) {
  const ms = timestamp(atMs);
  if (!isMeetCode(meetCode) || ms === null || !MOMENT_KINDS.includes(kind)) return null;
  return envelope('moment_marked', { meet_code: meetCode, at_ms: ms, kind });
}

/**
 * Screen sharing changed at `atMs`: `presenting` with `presenter` (`null` when the name
 * could not be read), or nobody presents (never with a name). Needs
 * FEATURE_PRESENTATION_CHANGED.
 */
export function buildPresentationChanged(meetCode, atMs, presenting, presenter) {
  const ms = timestamp(atMs);
  if (!isMeetCode(meetCode) || ms === null || typeof presenting !== 'boolean') return null;
  return envelope('presentation_changed', {
    meet_code: meetCode,
    at_ms: ms,
    presenting,
    presenter: presenting ? cleanText(presenter, LIMITS.name) : null,
  });
}

function advertises(features, feature) {
  return Array.isArray(features) && features.includes(feature);
}

/**
 * The message for a change of speakers: `speakers_changed` when the app advertised it,
 * else the legacy `speaker_changed` with the first name (or nobody).
 */
export function speakerMessage(meetCode, names, at, features) {
  if (advertises(features, FEATURE_SPEAKERS_CHANGED)) {
    return buildSpeakersChanged(meetCode, names, at);
  }
  const first = cleanNames(names, 1)[0];
  return buildSpeakerChanged(meetCode, first === undefined ? null : first, at);
}

/** `self_identified` when the app advertised it, else `null` (older apps reject it). */
export function selfMessage(meetCode, name, features) {
  return advertises(features, FEATURE_SELF_IDENTIFIED) ? buildSelfIdentified(meetCode, name) : null;
}

/** `consent_notice_sent` when the app advertised it, else `null` (older apps reject it). */
export function consentNoticeMessage(meetCode, names, sentAt, features) {
  return advertises(features, FEATURE_CONSENT_NOTICE_SENT)
    ? buildConsentNoticeSent(meetCode, names, sentAt)
    : null;
}

/** `moment_marked` when the app advertised it, else `null` (older apps reject it). */
export function momentMessage(meetCode, atMs, kind, features) {
  return advertises(features, FEATURE_MOMENT_MARKED) ? buildMomentMarked(meetCode, atMs, kind) : null;
}

/** `presentation_changed` when the app advertised it, else `null`. */
export function presentationMessage(meetCode, atMs, presenting, presenter, features) {
  return advertises(features, FEATURE_PRESENTATION_CHANGED)
    ? buildPresentationChanged(meetCode, atMs, presenting, presenter)
    : null;
}

/** `recording_since_ms` of an app status: a valid timestamp, else `null` (older apps). */
export function cleanSince(value) {
  return timestamp(value);
}

/** Feature names from an app status: short strings only, at most LIMITS.features. */
export function cleanFeatures(features) {
  if (!Array.isArray(features)) return [];
  return features
    .filter((f) => typeof f === 'string' && f.length > 0 && f.length <= LIMITS.feature)
    .slice(0, LIMITS.features);
}

export function buildMeetingEnded(meetCode, at) {
  const ms = timestamp(at);
  if (!isMeetCode(meetCode) || ms === null) return null;
  return envelope('meeting_ended', { meet_code: meetCode, at: ms });
}

function isCleanString(value, max, allowNull) {
  if (value === null || value === undefined) return allowNull;
  return typeof value === 'string' && cleanText(value, max) === value;
}

const FIELDS = {
  hello: ['extension_version'],
  get_status: [],
  meeting_started: ['meet_code', 'title', 'url', 'started_at'],
  participants: ['meet_code', 'names'],
  speaker_changed: ['meet_code', 'name', 'at'],
  speakers_changed: ['meet_code', 'names', 'at'],
  self_identified: ['meet_code', 'name'],
  meeting_ended: ['meet_code', 'at'],
  consent_notice_sent: ['meet_code', 'sent_at', 'participants'],
  moment_marked: ['meet_code', 'at_ms', 'kind'],
  presentation_changed: ['meet_code', 'at_ms', 'presenting', 'presenter'],
};

/**
 * Second line of defence in the service worker: only well-formed messages of the known
 * types (with no extra fields) are forwarded to the native host.
 */
export function isValidOutgoing(message) {
  if (!message || typeof message !== 'object' || Array.isArray(message)) return false;
  if (message.protocol_version !== PROTOCOL_VERSION) return false;
  const fields = FIELDS[message.type];
  if (!fields) return false;
  const keys = Object.keys(message).filter((k) => k !== 'protocol_version' && k !== 'type');
  if (keys.some((k) => !fields.includes(k))) return false;
  switch (message.type) {
    case 'hello':
      return isCleanString(message.extension_version, LIMITS.extensionVersion, false);
    case 'get_status':
      return true;
    case 'meeting_started':
      return (
        isMeetCode(message.meet_code) &&
        isCleanString(message.title, LIMITS.title, true) &&
        typeof message.url === 'string' &&
        message.url.startsWith(MEET_URL_PREFIX) &&
        message.url.length <= LIMITS.url &&
        timestamp(message.started_at) !== null
      );
    case 'participants':
      return (
        isMeetCode(message.meet_code) &&
        Array.isArray(message.names) &&
        message.names.length <= LIMITS.participants &&
        message.names.every((n) => isCleanString(n, LIMITS.name, false))
      );
    case 'speaker_changed':
      return (
        isMeetCode(message.meet_code) &&
        isCleanString(message.name, LIMITS.name, true) &&
        timestamp(message.at) !== null
      );
    case 'speakers_changed':
      return (
        isMeetCode(message.meet_code) &&
        Array.isArray(message.names) &&
        message.names.length <= LIMITS.activeSpeakers &&
        message.names.every((n) => isCleanString(n, LIMITS.name, false)) &&
        timestamp(message.at) !== null
      );
    case 'self_identified':
      return isMeetCode(message.meet_code) && isCleanString(message.name, LIMITS.name, false);
    case 'meeting_ended':
      return isMeetCode(message.meet_code) && timestamp(message.at) !== null;
    case 'consent_notice_sent':
      return (
        isMeetCode(message.meet_code) &&
        timestamp(message.sent_at) !== null &&
        Array.isArray(message.participants) &&
        message.participants.length <= LIMITS.participants &&
        message.participants.every((n) => isCleanString(n, LIMITS.name, false))
      );
    case 'moment_marked':
      return (
        isMeetCode(message.meet_code) &&
        timestamp(message.at_ms) !== null &&
        MOMENT_KINDS.includes(message.kind)
      );
    case 'presentation_changed':
      return (
        isMeetCode(message.meet_code) &&
        timestamp(message.at_ms) !== null &&
        typeof message.presenting === 'boolean' &&
        isCleanString(message.presenter, LIMITS.name, true) &&
        (message.presenting || message.presenter === null || message.presenter === undefined)
      );
    default:
      return false;
  }
}

/** Status shown while the host or the app cannot be reached. */
export function offlineStatus(reason) {
  return {
    app_running: false,
    recording: false,
    auto_record_enabled: false,
    reason,
    features: [],
  };
}
