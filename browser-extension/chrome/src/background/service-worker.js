// Owns the native messaging port to Scrivano's host (com.scrivano.bridge): connects,
// reconnects with backoff, forwards validated messages from Meet tabs, and relays the
// app status to Meet tabs and the popup. No network requests.

import { nextDelay } from '../shared/backoff.js';
import { MEET_URL_PREFIX } from '../shared/meet-code.js';
import {
  buildGetStatus,
  buildHello,
  cleanFeatures,
  cleanSince,
  HOST_NAME,
  isValidOutgoing,
  offlineStatus,
} from '../shared/protocol.js';

let port = null;
let attempt = 0;
let retryTimer = null;
let status = offlineStatus('connecting');
let domHealth = null;
const meetTabs = new Set();

function log(...args) {
  console.info('[Scrivano]', ...args);
}

function setStatus(next) {
  status = next;
  chrome.storage.session.set({ status, domHealth }).catch(() => {});
  for (const tabId of meetTabs) {
    chrome.tabs.sendMessage(tabId, { kind: 'status', status }).catch(() => meetTabs.delete(tabId));
  }
}

function scheduleReconnect() {
  if (retryTimer !== null) return;
  const delay = nextDelay(attempt++);
  retryTimer = setTimeout(() => {
    retryTimer = null;
    connect();
  }, delay);
}

function post(message) {
  if (!port || !isValidOutgoing(message)) return false;
  try {
    port.postMessage(message);
    return true;
  } catch (error) {
    log('post failed', error);
    return false;
  }
}

function onHostMessage(message) {
  if (!message || typeof message !== 'object') return;
  if (message.type === 'status') {
    attempt = 0;
    setStatus({
      app_running: Boolean(message.app_running),
      recording: Boolean(message.recording),
      auto_record_enabled: Boolean(message.auto_record_enabled),
      reason: message.reason || null,
      // Optional messages the app accepts (absent in apps before 2.2.1).
      features: cleanFeatures(message.features),
      // When the recording clock started (pauses excluded; absent in older apps).
      recording_since_ms: cleanSince(message.recording_since_ms),
    });
  } else if (message.type === 'error') {
    log('host error', message.code, message.message);
  }
}

function connect() {
  if (port) return;
  try {
    port = chrome.runtime.connectNative(HOST_NAME);
  } catch (error) {
    log('connectNative failed', error);
    port = null;
    setStatus(offlineStatus('host_missing'));
    scheduleReconnect();
    return;
  }
  port.onMessage.addListener(onHostMessage);
  port.onDisconnect.addListener(() => {
    const reason = chrome.runtime.lastError ? chrome.runtime.lastError.message : '';
    log('host disconnected', reason);
    port = null;
    // "Specified native messaging host not found." means the host manifest is missing.
    setStatus(offlineStatus(/not found/i.test(reason) ? 'host_missing' : 'host_disconnected'));
    scheduleReconnect();
  });
  post(buildHello(chrome.runtime.getManifest().version));
}

function fromMeetTab(sender) {
  return (
    sender.id === chrome.runtime.id &&
    sender.tab &&
    typeof sender.url === 'string' &&
    sender.url.startsWith(MEET_URL_PREFIX)
  );
}

function fromExtensionPage(sender) {
  return sender.id === chrome.runtime.id && !sender.tab;
}

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || typeof message !== 'object') return false;
  if (!fromMeetTab(sender) && !fromExtensionPage(sender)) return false;
  connect();
  if (sender.tab && fromMeetTab(sender)) meetTabs.add(sender.tab.id);
  switch (message.kind) {
    case 'meet_event':
      if (fromMeetTab(sender)) post(message.message);
      return false;
    case 'dom_health':
      if (fromMeetTab(sender) && message.health && typeof message.health === 'object') {
        domHealth = {
          inCall: Boolean(message.health.inCall),
          participants: Boolean(message.health.participants),
          speaker: Boolean(message.health.speaker),
        };
        chrome.storage.session.set({ domHealth }).catch(() => {});
      }
      return false;
    case 'get_status':
      post(buildGetStatus());
      sendResponse({ status, domHealth });
      return false;
    default:
      return false;
  }
});

chrome.tabs.onRemoved.addListener((tabId) => meetTabs.delete(tabId));
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();
