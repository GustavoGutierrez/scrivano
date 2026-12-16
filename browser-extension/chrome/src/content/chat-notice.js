// "Notify in chat": puts the recording notice in Meet's chat box for the user to send.
// It never sends the message itself (no Enter, no click on Send). When the chat cannot
// be filled it copies the message to the clipboard instead. Pure: the document, the
// clipboard writer and the timing are passed in, so `node --test` can fake them.

import { findChatInput, findChatToggle, readChatMessages } from './meet-dom.js';

const TIMEOUT_MS = 3000;
const INTERVAL_MS = 100;
/** How long to wait for the person to press Send after the box was filled. */
export const SEND_TIMEOUT_MS = 2 * 60 * 1000;
const SEND_INTERVAL_MS = 500;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Polls `find()` until it returns something or `timeoutMs` passes; `null` on timeout. */
async function waitFor(find, timeoutMs, intervalMs) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = find();
    if (found) return found;
    if (Date.now() >= deadline) return null;
    await sleep(intervalMs);
  }
}

function eventFor(doc, type) {
  const view = doc.defaultView;
  const EventCtor = (view && view.Event) || Event;
  return new EventCtor(type, { bubbles: true });
}

function fill(doc, input, text) {
  input.value = text;
  // Meet enables its Send button on `input`.
  input.dispatchEvent(eventFor(doc, 'input'));
  input.focus();
}

async function copy(writeClipboard, text) {
  if (typeof writeClipboard !== 'function') return 'failed';
  try {
    await writeClipboard(text);
    return 'copied';
  } catch {
    return 'failed';
  }
}

/**
 * Fills Meet's chat box with `text` (opening the chat panel if needed) and focuses it.
 * Returns `'filled'`; `'copied'` when the chat was not found in time or already holds a
 * draft (never overwritten) and `text` went to the clipboard; `'failed'` when even the
 * clipboard refused. Never throws.
 */
export async function notifyInChat(
  doc,
  text,
  { writeClipboard, timeoutMs = TIMEOUT_MS, intervalMs = INTERVAL_MS } = {},
) {
  try {
    let input = findChatInput(doc);
    if (!input) {
      const toggle = findChatToggle(doc);
      // A pressed toggle means the panel is already open: a click would close it.
      if (toggle && toggle.getAttribute('aria-pressed') !== 'true') toggle.click();
      input = await waitFor(() => findChatInput(doc), timeoutMs, intervalMs);
    }
    if (input && !String(input.value || '').trim()) {
      fill(doc, input, text);
      return 'filled';
    }
  } catch {
    // Unexpected markup: fall back to the clipboard below.
  }
  return copy(writeClipboard, text);
}

function normalize(value) {
  return String(value == null ? '' : value).replace(/\s+/g, ' ').trim();
}

function countWith(doc, text) {
  return readChatMessages(doc).filter((message) => message.includes(text)).length;
}

/**
 * Watches for the person sending `text` (filled by `notifyInChat`). Sent means only that a
 * chat message containing `text` appears (more of them than when watching began). An emptied
 * chat box is deliberately not a send: it would record proof of a notice nobody saw.
 * Gives up after `timeoutMs`. Returns `{ done, cancel }`: `done` resolves `true` once
 * sent, `false` on timeout or `cancel()`. Polls (no observers left behind); never throws.
 */
export function watchChatSent(
  doc,
  text,
  { timeoutMs = SEND_TIMEOUT_MS, intervalMs = SEND_INTERVAL_MS } = {},
) {
  const target = normalize(text);
  let finish;
  const done = new Promise((resolve) => {
    finish = resolve;
  });
  let timer = null;
  let deadline = null;
  let settled = false;
  const stop = (result) => {
    if (settled) return;
    settled = true;
    clearInterval(timer);
    clearTimeout(deadline);
    finish(result);
  };
  if (!target) {
    stop(false);
    return { done, cancel: () => {} };
  }
  let before;
  try {
    before = countWith(doc, target);
  } catch {
    stop(false);
    return { done, cancel: () => {} };
  }
  timer = setInterval(() => {
    try {
      if (countWith(doc, target) > before) stop(true);
    } catch {
      // Unexpected markup: keep trying until the deadline.
    }
  }, intervalMs);
  deadline = setTimeout(() => stop(false), timeoutMs);
  return { done, cancel: () => stop(false) };
}
