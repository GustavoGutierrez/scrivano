// Meet tab: detects the call, its participants, who is speaking and your own name, and
// sends protocol messages to the service worker. Shows the consent notice while Scrivano
// records. No audio, no network requests.
//
// Every call to the extension runtime goes through runtime-guard.js: after the extension
// is reloaded or updated this script is orphaned (it keeps running in the open tab), so
// it then tears itself down once and never touches `chrome.*` again.

import { parseMeetCode } from '../shared/meet-code.js';
import {
  buildMeetingEnded,
  buildMeetingStarted,
  buildParticipants,
  selfMessage,
  speakerMessage,
} from '../shared/protocol.js';
import { createConsentNotice } from './consent-notice.js';
import {
  isInCall,
  learnSelfNames,
  readActiveSpeakers,
  readParticipants,
  readTitle,
  selectorHealth,
} from './meet-dom.js';
import { isContextAlive, safeCall, safeSend } from './runtime-guard.js';
import { SpeakerTracker } from './speaker-tracker.js';

const THROTTLE_MS = 250;
const TICK_MS = 1000;

const state = {
  dead: false,
  meetCode: null,
  participantsKey: '',
  appRunning: false,
  lastHealthKey: '',
  // Optional messages the app accepts (from its last status).
  features: [],
  // Your own name(s), learned before joining; never reported as a participant.
  selfNames: new Set(),
  // The self name already sent for this meeting (`null`: none yet).
  selfSent: null,
};
const tracker = new SpeakerTracker();
let notice = null;
let tickTimer = null;
let throttleTimer = null;
let observer = null;

/** Stops everything once the extension context is gone (reload or update). */
function teardown() {
  if (state.dead) return;
  state.dead = true;
  clearInterval(tickTimer);
  clearTimeout(throttleTimer);
  if (observer) observer.disconnect();
  window.removeEventListener('pagehide', endMeeting);
  if (notice) notice.destroy();
  console.info('[Scrivano] extension reloaded or updated: this tab stops reporting until it is reloaded');
}

function message(key) {
  return safeCall(() => chrome.i18n.getMessage(key), teardown, '') || '';
}

function runtimeSend(payload) {
  if (state.dead) return Promise.resolve(undefined);
  return safeSend(safeCall(() => chrome.runtime, teardown, undefined), payload, teardown);
}

function send(protocolMessage) {
  if (!protocolMessage) return;
  runtimeSend({ kind: 'meet_event', message: protocolMessage });
}

function startMeeting(code) {
  state.meetCode = code;
  state.participantsKey = '';
  state.selfSent = null;
  tracker.reset();
  send(buildMeetingStarted({ meetCode: code, title: readTitle(document, code), startedAt: Date.now() }));
}

function endMeeting() {
  if (!state.meetCode) return;
  send(buildMeetingEnded(state.meetCode, Date.now()));
  state.meetCode = null;
  state.selfSent = null;
  tracker.reset();
}

function reportParticipants(force) {
  const names = readParticipants(document, state.selfNames);
  if (names === null) return;
  const key = JSON.stringify(names);
  if (!force && key === state.participantsKey) return;
  state.participantsKey = key;
  send(buildParticipants(state.meetCode, names));
}

/** Your first learned name, once per meeting (again if it changes), to apps that want it. */
function reportSelf() {
  const [name] = state.selfNames;
  if (!name || name === state.selfSent) return;
  const outgoing = selfMessage(state.meetCode, name, state.features);
  if (!outgoing) return;
  send(outgoing);
  state.selfSent = name;
}

function reportHealth() {
  const health = selectorHealth(document, state.selfNames);
  const key = JSON.stringify(health);
  if (key === state.lastHealthKey) return;
  state.lastHealthKey = key;
  runtimeSend({ kind: 'dom_health', health });
}

function check() {
  if (state.dead) return;
  // An orphaned script may have nothing to send for a long time: notice it on the tick.
  if (!isContextAlive(safeCall(() => chrome.runtime, teardown, undefined))) {
    teardown();
    return;
  }
  const now = Date.now();
  const code = parseMeetCode(location.href);
  learnSelfNames(document, state.selfNames);
  const inCall = Boolean(code) && isInCall(document);
  if (state.meetCode && (!inCall || code !== state.meetCode)) endMeeting();
  if (inCall && !state.meetCode) startMeeting(code);
  if (!state.meetCode) return;
  reportParticipants(false);
  reportSelf();
  const speakers = readActiveSpeakers(document, state.selfNames);
  const change = speakers === undefined ? tracker.flush(now) : tracker.observe(speakers, now);
  if (change) send(speakerMessage(state.meetCode, change.names, change.at, state.features));
  reportHealth();
}

function scheduleCheck() {
  if (state.dead || throttleTimer !== null) return;
  throttleTimer = setTimeout(() => {
    throttleTimer = null;
    check();
  }, THROTTLE_MS);
}

function applyStatus(status) {
  if (state.dead || !status) return;
  const wasRunning = state.appRunning;
  state.appRunning = Boolean(status.app_running);
  state.features = Array.isArray(status.features) ? status.features : [];
  if (notice) notice.update(Boolean(status.app_running && status.recording && state.meetCode));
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
    state.selfSent = null;
    reportSelf();
  }
}

function onRuntimeMessage(incoming, sender) {
  if (state.dead) return;
  const ownId = safeCall(() => chrome.runtime.id, teardown, undefined);
  if (!ownId || sender.id !== ownId || !incoming || incoming.kind !== 'status') return;
  applyStatus(incoming.status);
}

function start() {
  notice = createConsentNotice(document, {
    text: message('NOTICE_RECORDING'),
    dismissLabel: message('NOTICE_DISMISS'),
  });
  if (state.dead) return;
  safeCall(() => chrome.runtime.onMessage.addListener(onRuntimeMessage), teardown, undefined);
  if (state.dead) return;
  observer = new MutationObserver(scheduleCheck);
  observer.observe(document.documentElement, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ['class', 'data-self-name', 'data-participant-id', 'aria-label'],
  });
  tickTimer = setInterval(check, TICK_MS);
  window.addEventListener('pagehide', endMeeting);
  runtimeSend({ kind: 'get_status' }).then((reply) => applyStatus(reply && reply.status));
  check();
}

start();
