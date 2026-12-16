// Meet tab: detects the call, its participants, who is speaking and your own name, and
// sends protocol messages to the service worker. While Scrivano records it shows ONE
// floating panel (scrivano-pill.js): the elapsed time, the consent notice and its state
// in the chat (telling the app, if it wants to know), people who join later, and "Mark
// moment" (also Ctrl+Alt+B). It also reports when someone starts or stops presenting.
// No audio, no network requests; only the panel's position is stored.
//
// Every call to the extension runtime goes through runtime-guard.js: after the extension
// is reloaded or updated this script is orphaned (it keeps running in the open tab), so
// it then tears itself down once and never touches `chrome.*` again.

import { parseMeetCode } from '../shared/meet-code.js';
import {
  buildMeetingEnded,
  buildMeetingStarted,
  buildParticipants,
  consentNoticeMessage,
  FEATURE_MOMENT_MARKED,
  momentMessage,
  presentationMessage,
  selfMessage,
  speakerMessage,
} from '../shared/protocol.js';
import { notifyInChat, watchChatSent } from './chat-notice.js';
import { formatJoinerNames, LateJoinerTracker } from './late-joiners.js';
import { MARK_SHORTCUT_LABEL, shouldMark } from './moment-shortcut.js';
import { PresentationTracker } from './presentation-tracker.js';
import { createScrivanoPill } from './scrivano-pill.js';
import {
  isInCall,
  learnSelfNames,
  readActiveSpeakers,
  readParticipants,
  readPresentation,
  readTitle,
  selectorHealth,
} from './meet-dom.js';
import { isContextAlive, safeCall, safeSend } from './runtime-guard.js';
import { SpeakerTracker } from './speaker-tracker.js';

const THROTTLE_MS = 250;
const TICK_MS = 1000;
// chrome.storage.local key: only {x, y} of the panel on the page.
const POSITION_KEY = 'scrivanoPanelPosition';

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
  // Scrivano is recording (from its last status).
  appRecording: false,
  // Epoch ms the recording clock started from (pauses excluded); `null`: unknown.
  recordingSince: null,
};
const tracker = new SpeakerTracker();
// Who is presenting (debounced against flicker).
const presentations = new PresentationTracker();
// People told about the recording, and who joined after that.
const joiners = new LateJoinerTracker();
// Watch for the person sending the notice in the chat (`null`: none).
let sendWatch = null;
// The single in-call panel.
let pill = null;
let tickTimer = null;
let throttleTimer = null;
let observer = null;

/** Stops everything once the extension context is gone (reload or update). */
function teardown() {
  if (state.dead) return;
  state.dead = true;
  clearInterval(tickTimer);
  clearTimeout(throttleTimer);
  stopSendWatch();
  if (observer) observer.disconnect();
  window.removeEventListener('pagehide', endMeeting);
  window.removeEventListener('keydown', onKeyDown, true);
  if (pill) pill.destroy();
  console.info('[Scrivano] extension reloaded or updated: this tab stops reporting until it is reloaded');
}

function message(key, substitutions) {
  return safeCall(() => chrome.i18n.getMessage(key, substitutions), teardown, '') || '';
}

const CHAT_STATUS = {
  filled: 'NOTICE_CHAT_READY',
  copied: 'NOTICE_CHAT_COPIED',
  failed: 'NOTICE_CHAT_FAILED',
};

/** The other people in the call now (never you); `[]` when they cannot be read. */
function otherParticipants() {
  return readParticipants(document, state.selfNames) || [];
}

function stopSendWatch() {
  if (sendWatch) sendWatch.cancel();
  sendWatch = null;
}

/** New recording or meeting: nobody has been told yet. */
function resetConsent() {
  stopSendWatch();
  joiners.reset();
}

/** The person sent the notice: confirm it, remember who was told, tell the app. */
function noticeSent() {
  const names = otherParticipants();
  joiners.setBaseline(names);
  if (pill) pill.setNotice(message('NOTICE_SENT_AT', [clockTime()]), { pending: false });
  send(consentNoticeMessage(state.meetCode, names, Date.now(), state.features));
}

/** Waits (up to ~2 min) for the filled message to be sent; only a real send counts. */
function watchForSend(text) {
  stopSendWatch();
  const watch = watchChatSent(document, text);
  sendWatch = watch;
  watch.done.then((sent) => {
    if (sendWatch === watch) sendWatch = null;
    if (sent && !state.dead && state.appRecording && state.meetCode) noticeSent();
  });
}

/** "10:03" in the person's locale. */
function clockTime() {
  return new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

/** "Notify in chat": fills Meet's chat box (or copies the message) and shows the state. */
async function notifyParticipantsInChat() {
  const text = message('NOTICE_CHAT_MESSAGE');
  const result = await notifyInChat(document, text, {
    writeClipboard: (value) => navigator.clipboard.writeText(value),
  });
  if (state.dead) return;
  if (result === 'filled') watchForSend(text);
  // Still pending: only a real send in the chat (or "Got it") counts as told.
  if (pill) pill.setNotice(message(CHAT_STATUS[result]), { pending: true });
}

/** Dismissed without sending: the people in the call now count as told. */
function noticeDismissed() {
  if (state.appRecording && state.meetCode) joiners.setBaseline(otherParticipants());
}

function lateJoinerText(names) {
  const list = formatJoinerNames(names, message);
  return message(names.length === 1 ? 'NOTICE_LATE_JOINER_ONE' : 'NOTICE_LATE_JOINERS_MANY', [list]);
}

/** Shows the notice again, naming the people who joined after it. */
function checkLateJoiners(now) {
  if (!state.appRecording) return;
  const names = readParticipants(document, state.selfNames);
  if (names === null) return;
  const joined = joiners.observe(names, now);
  if (joined && pill) pill.remind(lateJoinerText(joined));
}

function runtimeSend(payload) {
  if (state.dead) return Promise.resolve(undefined);
  return safeSend(safeCall(() => chrome.runtime, teardown, undefined), payload, teardown);
}

function send(protocolMessage) {
  if (!protocolMessage) return;
  runtimeSend({ kind: 'meet_event', message: protocolMessage });
}

/** Sends a mark of this moment; `false` when it cannot be sent (not recording, old app). */
function markMoment(kind) {
  if (state.dead || !state.appRecording || !state.meetCode) return false;
  const outgoing = momentMessage(state.meetCode, Date.now(), kind, state.features);
  if (!outgoing) return false;
  send(outgoing);
  return true;
}

/** The panel shows while Scrivano records this call; marks need an app that takes them. */
function updatePill() {
  if (!pill) return;
  pill.update({
    recording: Boolean(state.appRecording && state.meetCode),
    since: state.recordingSince,
    canMark: state.features.includes(FEATURE_MOMENT_MARKED),
    now: Date.now(),
  });
}

/** Ctrl+Alt+B outside any text field marks the moment (only while the panel shows). */
function onKeyDown(event) {
  if (state.dead || !state.appRecording || !state.meetCode) return;
  if (!state.features.includes(FEATURE_MOMENT_MARKED) || !shouldMark(event)) return;
  event.preventDefault();
  event.stopPropagation();
  if (pill) pill.mark('none');
}

function sendPresentation(change) {
  send(presentationMessage(state.meetCode, change.at, change.presenting, change.presenter, state.features));
}

/** Presentation readings never break anything else: any failure reads as nobody. */
function checkPresentation(now) {
  let change = null;
  try {
    change = presentations.observe(readPresentation(document, state.selfNames), now);
  } catch {
    change = null;
  }
  if (change) sendPresentation(change);
}

function startMeeting(code) {
  state.meetCode = code;
  state.participantsKey = '';
  state.selfSent = null;
  tracker.reset();
  presentations.reset();
  resetConsent();
  send(buildMeetingStarted({ meetCode: code, title: readTitle(document, code), startedAt: Date.now() }));
}

function endMeeting() {
  if (!state.meetCode) return;
  send(buildMeetingEnded(state.meetCode, Date.now()));
  state.meetCode = null;
  state.selfSent = null;
  tracker.reset();
  presentations.reset();
  resetConsent();
  updatePill();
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
  if (pill) pill.tick(now);
  const code = parseMeetCode(location.href);
  learnSelfNames(document, state.selfNames);
  const inCall = Boolean(code) && isInCall(document);
  if (state.meetCode && (!inCall || code !== state.meetCode)) endMeeting();
  if (inCall && !state.meetCode) {
    startMeeting(code);
    updatePill();
  }
  if (!state.meetCode) return;
  reportParticipants(false);
  reportSelf();
  checkLateJoiners(now);
  const speakers = readActiveSpeakers(document, state.selfNames);
  const change = speakers === undefined ? tracker.flush(now) : tracker.observe(speakers, now);
  if (change) send(speakerMessage(state.meetCode, change.names, change.at, state.features));
  checkPresentation(now);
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
  state.recordingSince = Number.isSafeInteger(status.recording_since_ms) ? status.recording_since_ms : null;
  const recording = Boolean(status.app_running && status.recording);
  // The recording ended: the next one starts with nobody told.
  if (state.appRecording && !recording) resetConsent();
  // The recording started mid-presentation: the app only keeps changes while recording.
  const startedRecording = !state.appRecording && recording;
  state.appRecording = recording;
  if (startedRecording && state.meetCode && presentations.current().presenting) {
    sendPresentation({ ...presentations.current(), at: Date.now() });
  }
  updatePill();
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

/** The panel's position, through the guarded runtime; failures fall back to the default. */
const positionStorage = {
  load() {
    const pending = safeCall(() => chrome.storage.local.get(POSITION_KEY), teardown, null);
    return Promise.resolve(pending)
      .then((value) => (value && value[POSITION_KEY]) || null)
      .catch(() => null);
  },
  save(position) {
    const pending = safeCall(() => chrome.storage.local.set({ [POSITION_KEY]: position }), teardown, null);
    if (pending && typeof pending.catch === 'function') pending.catch(() => {});
  },
};

function start() {
  pill = createScrivanoPill(document, {
    labels: {
      region: message('PILL_REGION'),
      recording: message('PILL_RECORDING'),
      recordingFor: (time) => message('PILL_RECORDING_FOR', [time]),
      expand: message('PILL_EXPAND'),
      collapse: message('PILL_COLLAPSE'),
      mark: message('MOMENT_MARK'),
      kinds: {
        decision: message('MOMENT_DECISION'),
        task: message('MOMENT_TASK'),
        important: message('MOMENT_IMPORTANT'),
      },
      marked: (kind) => message('MOMENT_MARKED', [kind]),
      failed: message('MOMENT_FAILED'),
      shortcut: message('MOMENT_SHORTCUT', [MARK_SHORTCUT_LABEL]),
      notify: message('NOTICE_CHAT_BUTTON'),
      noticePending: message('NOTICE_PENDING'),
      dismiss: message('NOTICE_DISMISS'),
      responsibilityShort: message('POPUP_RESPONSIBILITY_SHORT'),
      responsibilityMore: message('POPUP_RESPONSIBILITY_MORE'),
      responsibilityFull: message('RESPONSIBILITY_FULL'),
    },
    onMark: markMoment,
    onNotify: notifyParticipantsInChat,
    onDismiss: noticeDismissed,
    storage: positionStorage,
    win: window,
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
  // Capture phase: before Meet's own handlers (Meet does not use Ctrl+Alt+B).
  window.addEventListener('keydown', onKeyDown, true);
  runtimeSend({ kind: 'get_status' }).then((reply) => applyStatus(reply && reply.status));
  check();
}

start();
