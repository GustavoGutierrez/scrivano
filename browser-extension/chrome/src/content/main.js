// Meet tab: detects the call, its participants and the active speaker, and sends
// protocol messages to the service worker. Shows the consent notice while Scrivano
// records. No audio, no network requests.

import { parseMeetCode } from '../shared/meet-code.js';
import {
  buildMeetingEnded,
  buildMeetingStarted,
  buildParticipants,
  buildSpeakerChanged,
} from '../shared/protocol.js';
import { createConsentNotice } from './consent-notice.js';
import { isInCall, readActiveSpeaker, readParticipants, readTitle, selectorHealth } from './meet-dom.js';
import { SpeakerTracker } from './speaker-tracker.js';

const THROTTLE_MS = 250;
const TICK_MS = 1000;

const state = {
  meetCode: null,
  participantsKey: '',
  appRunning: false,
  lastHealthKey: '',
};
const tracker = new SpeakerTracker();
const notice = createConsentNotice(document, {
  text: chrome.i18n.getMessage('NOTICE_RECORDING'),
  dismissLabel: chrome.i18n.getMessage('NOTICE_DISMISS'),
});

function send(message) {
  if (!message) return;
  chrome.runtime.sendMessage({ kind: 'meet_event', message }).catch(() => {});
}

function startMeeting(code) {
  state.meetCode = code;
  state.participantsKey = '';
  tracker.reset();
  send(buildMeetingStarted({ meetCode: code, title: readTitle(document, code), startedAt: Date.now() }));
}

function endMeeting() {
  if (!state.meetCode) return;
  send(buildMeetingEnded(state.meetCode, Date.now()));
  state.meetCode = null;
  tracker.reset();
}

function reportParticipants(force) {
  const names = readParticipants(document);
  if (names === null) return;
  const key = JSON.stringify(names);
  if (!force && key === state.participantsKey) return;
  state.participantsKey = key;
  send(buildParticipants(state.meetCode, names));
}

function reportHealth() {
  const health = selectorHealth(document);
  const key = JSON.stringify(health);
  if (key === state.lastHealthKey) return;
  state.lastHealthKey = key;
  chrome.runtime.sendMessage({ kind: 'dom_health', health }).catch(() => {});
}

function check() {
  const now = Date.now();
  const code = parseMeetCode(location.href);
  const inCall = Boolean(code) && isInCall(document);
  if (state.meetCode && (!inCall || code !== state.meetCode)) endMeeting();
  if (inCall && !state.meetCode) startMeeting(code);
  if (!state.meetCode) return;
  reportParticipants(false);
  const speaker = readActiveSpeaker(document);
  const change = speaker === undefined ? tracker.flush(now) : tracker.observe(speaker, now);
  if (change) send(buildSpeakerChanged(state.meetCode, change.name, change.at));
  reportHealth();
}

let scheduled = false;
function scheduleCheck() {
  if (scheduled) return;
  scheduled = true;
  setTimeout(() => {
    scheduled = false;
    check();
  }, THROTTLE_MS);
}

new MutationObserver(scheduleCheck).observe(document.documentElement, {
  subtree: true,
  childList: true,
  attributes: true,
  attributeFilter: ['class', 'data-self-name', 'data-participant-id', 'aria-label'],
});
setInterval(check, TICK_MS);
window.addEventListener('pagehide', endMeeting);

function applyStatus(status) {
  if (!status) return;
  const wasRunning = state.appRunning;
  state.appRunning = Boolean(status.app_running);
  notice.update(Boolean(status.app_running && status.recording && state.meetCode));
  // Scrivano opened (or reconnected) mid-call: tell it about the meeting again.
  if (state.appRunning && !wasRunning && state.meetCode) {
    send(
      buildMeetingStarted({
        meetCode: state.meetCode,
        title: readTitle(document, state.meetCode),
        startedAt: Date.now(),
      }),
    );
    reportParticipants(true);
  }
}

chrome.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== chrome.runtime.id || !message || message.kind !== 'status') return;
  applyStatus(message.status);
});

chrome.runtime
  .sendMessage({ kind: 'get_status' })
  .then((reply) => applyStatus(reply && reply.status))
  .catch(() => {});
check();
