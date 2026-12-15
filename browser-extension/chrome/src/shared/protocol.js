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
});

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

/** Unique, cleaned names (at most LIMITS.participants). */
export function cleanNames(names) {
  const seen = new Set();
  const out = [];
  for (const raw of Array.isArray(names) ? names : []) {
    const name = cleanText(raw, LIMITS.name);
    if (name && !seen.has(name)) {
      seen.add(name);
      out.push(name);
      if (out.length >= LIMITS.participants) break;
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
  meeting_ended: ['meet_code', 'at'],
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
    case 'meeting_ended':
      return isMeetCode(message.meet_code) && timestamp(message.at) !== null;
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
  };
}
