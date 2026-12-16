// chat-notice.js and the chat selectors in meet-dom.js against a tiny fake DOM (no
// dependencies). Meet's real chat markup needs a live call (see AGENTS.md, "Meet DOM").
import test from 'node:test';
import assert from 'node:assert/strict';

import { notifyInChat, watchChatSent } from '../src/content/chat-notice.js';
import { findChatInput, findChatToggle, readChatMessages } from '../src/content/meet-dom.js';

const MESSAGE = 'Heads-up: I am recording this meeting.';
const FAST = { timeoutMs: 40, intervalMs: 2 };

// Supports `tag`, `[attr]`, `[attr="v"]`, `tag[attr="v"]`, one descendant combinator
// (`[a="v"] tag`) and comma lists.
function matchesSimple(el, selector) {
  if (/^[a-z]+$/.test(selector)) return el.tag === selector;
  const m = /^([a-z]*)(?:\[([\w-]+)(?:="([^"]*)")?\])?$/.exec(selector);
  if (!m) throw new Error('unsupported selector ' + selector);
  const [, tag, attr, value] = m;
  if (tag && el.tag !== tag) return false;
  if (!attr) return true;
  if (!(attr in el.attrs)) return false;
  return value === undefined || el.attrs[attr] === value;
}

function matches(el, selector) {
  // Split on spaces outside `[...]` (attribute values may contain spaces).
  const parts = selector.trim().match(/(?:[^\s[]+|\[[^\]]*\])+/g);
  if (parts.length === 1) return matchesSimple(el, parts[0]);
  if (parts.length !== 2) throw new Error('unsupported selector ' + selector);
  if (!matchesSimple(el, parts[1])) return false;
  for (let up = el.parent; up; up = up.parent) {
    if (matchesSimple(up, parts[0])) return true;
  }
  return false;
}

function el(tag, attrs = {}, children = [], text = '') {
  const node = {
    tag,
    attrs,
    text,
    get textContent() {
      return [node.text, ...node.children.map((c) => c.textContent)].join(' ');
    },
    children: [],
    parent: null,
    value: '',
    events: [],
    clicks: 0,
    focused: false,
    getAttribute: (name) => (name in attrs ? attrs[name] : null),
    append(...kids) {
      for (const kid of kids) {
        kid.parent = node;
        node.children.push(kid);
      }
    },
    remove() {
      if (!node.parent) return;
      node.parent.children = node.parent.children.filter((c) => c !== node);
      node.parent = null;
    },
    descendants() {
      return node.children.flatMap((c) => [c, ...c.descendants()]);
    },
    querySelectorAll(selector) {
      const parts = selector.split(',').map((s) => s.trim());
      return node.descendants().filter((d) => parts.some((p) => matches(d, p)));
    },
    querySelector(selector) {
      return node.querySelectorAll(selector)[0] || null;
    },
    dispatchEvent(event) {
      node.events.push(event);
      return true;
    },
    focus() {
      node.focused = true;
    },
    click() {
      node.clicks += 1;
      if (node.onClick) node.onClick();
    },
  };
  node.append(...children);
  return node;
}

function chatPanel() {
  return el('div', { 'data-panel-id': '2' }, [el('textarea', { jsname: 'YPqjbf' })]);
}

function clipboard({ fail = false } = {}) {
  const writes = [];
  const writeClipboard = async (text) => {
    if (fail) throw new Error('denied');
    writes.push(text);
  };
  return { writes, writeClipboard };
}

test('finds the chat input and the chat toggle by their candidates', () => {
  const textarea = el('textarea', { 'aria-label': 'Enviar un mensaje' });
  const page = el('html', {}, [el('textarea', { 'aria-label': 'Other' }), textarea]);
  assert.equal(findChatInput(page), textarea);
  const toggle = el('button', { 'aria-label': 'Chatear con todos' });
  assert.equal(findChatToggle(el('html', {}, [toggle])), toggle);
  // Last resort: any textarea inside the chat side panel.
  const panel = chatPanel();
  panel.children[0].attrs.jsname = 'other';
  assert.equal(findChatInput(el('html', {}, [panel])), panel.children[0]);
  assert.equal(findChatInput(el('html', {}, [el('textarea', {})])), null, 'unrelated textarea');
  assert.equal(findChatToggle(el('html', {}, [el('button', {})])), null);
});

test('fills an open, empty chat input without sending it', async () => {
  const panel = chatPanel();
  const textarea = panel.children[0];
  const { writes, writeClipboard } = clipboard();
  const result = await notifyInChat(el('html', {}, [panel]), MESSAGE, { writeClipboard, ...FAST });
  assert.equal(result, 'filled');
  assert.equal(textarea.value, MESSAGE);
  assert.equal(textarea.focused, true);
  assert.deepEqual(textarea.events.map((e) => [e.type, e.bubbles]), [['input', true]]);
  assert.deepEqual(writes, []);
});

test('opens the chat panel, waits for the input and fills it; never presses Enter', async () => {
  const page = el('html', {});
  const toggle = el('button', { 'aria-label': 'Chat with everyone' });
  // Meet renders the panel a moment after the click.
  toggle.onClick = () => setTimeout(() => page.append(chatPanel()), 5);
  page.append(toggle);
  const { writes, writeClipboard } = clipboard();
  const result = await notifyInChat(page, MESSAGE, { writeClipboard, ...FAST });
  assert.equal(result, 'filled');
  assert.equal(toggle.clicks, 1);
  const textarea = findChatInput(page);
  assert.equal(textarea.value, MESSAGE);
  assert.ok(textarea.events.every((e) => e.type === 'input'), 'no keyboard event');
  assert.deepEqual(writes, []);
});

test('does not close a chat panel that is already open', async () => {
  const toggle = el('button', { 'aria-label': 'Chat with everyone', 'aria-pressed': 'true' });
  const { writes, writeClipboard } = clipboard();
  const result = await notifyInChat(el('html', {}, [toggle]), MESSAGE, { writeClipboard, ...FAST });
  assert.equal(toggle.clicks, 0);
  assert.equal(result, 'copied');
  assert.deepEqual(writes, [MESSAGE]);
});

test('never overwrites a draft: copies to the clipboard instead', async () => {
  const panel = chatPanel();
  const textarea = panel.children[0];
  textarea.value = 'my own draft';
  const { writes, writeClipboard } = clipboard();
  const result = await notifyInChat(el('html', {}, [panel]), MESSAGE, { writeClipboard, ...FAST });
  assert.equal(result, 'copied');
  assert.equal(textarea.value, 'my own draft');
  assert.deepEqual(textarea.events, []);
  assert.deepEqual(writes, [MESSAGE]);
});

test('no chat and no toggle: clipboard fallback after the timeout', async () => {
  const { writes, writeClipboard } = clipboard();
  const started = Date.now();
  const result = await notifyInChat(el('html', {}), MESSAGE, { writeClipboard, ...FAST });
  assert.equal(result, 'copied');
  assert.deepEqual(writes, [MESSAGE]);
  assert.ok(Date.now() - started < 1000);
});

test('toggle clicked but the chat never appears: clipboard fallback', async () => {
  const toggle = el('button', { jsname: 'A5il2e' });
  const { writes, writeClipboard } = clipboard();
  const result = await notifyInChat(el('html', {}, [toggle]), MESSAGE, { writeClipboard, ...FAST });
  assert.equal(toggle.clicks, 1);
  assert.equal(result, 'copied');
  assert.deepEqual(writes, [MESSAGE]);
});

test('clipboard rejected too: failed, never throws', async () => {
  const { writeClipboard } = clipboard({ fail: true });
  assert.equal(await notifyInChat(el('html', {}), MESSAGE, { writeClipboard, ...FAST }), 'failed');
  assert.equal(await notifyInChat(el('html', {}), MESSAGE, { ...FAST }), 'failed', 'no clipboard');
});

// ── Send detection ───────────────────────────────────────────────────────────

const WATCH = { timeoutMs: 200, intervalMs: 5 };

function chatWithMessages(...texts) {
  const list = el('div', { role: 'list' });
  for (const text of texts) list.append(el('div', { 'data-message-id': String(Math.random()) }, [], text));
  const panel = el('div', { 'data-panel-id': '2' }, [list, el('textarea', { jsname: 'YPqjbf' })]);
  return { page: el('html', {}, [panel]), list, textarea: panel.children[1] };
}

function wait(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

test('reads the chat messages by their candidates', () => {
  const { page } = chatWithMessages('Hola', `Gus  10:03 ${MESSAGE}`);
  assert.deepEqual(readChatMessages(page), ['Hola', `Gus 10:03 ${MESSAGE}`]);
  assert.deepEqual(readChatMessages(el('html', {})), []);
});

test('our message appearing in the chat list confirms the send', async () => {
  const { page, list, textarea } = chatWithMessages('Hola');
  textarea.value = MESSAGE;
  const watch = watchChatSent(page, MESSAGE, WATCH);
  await wait(20);
  // Meet renders the sent message with the sender and the time around it.
  list.append(el('div', { 'data-message-id': 'm2' }, [el('span', {}, [], 'Gus'), el('span', {}, [], MESSAGE)]));
  assert.equal(await watch.done, true);
});

test('a copy of the message already in the chat does not count', async () => {
  const { page, textarea } = chatWithMessages(MESSAGE);
  textarea.value = MESSAGE;
  const watch = watchChatSent(page, MESSAGE, WATCH);
  assert.equal(await watch.done, false, 'times out');
});

test('a box that is cleared without the message appearing is not a send', async () => {
  // Proof of notice must never be recorded for a message nobody saw (select-all + delete).
  const { page, textarea } = chatWithMessages();
  textarea.value = MESSAGE;
  const watch = watchChatSent(page, MESSAGE, WATCH);
  await wait(20);
  textarea.value = '';
  assert.equal(await watch.done, false);
});

test('an edited draft that is cleared, or a closed chat, is not a send', async () => {
  const { page, textarea } = chatWithMessages();
  textarea.value = MESSAGE;
  const watch = watchChatSent(page, MESSAGE, WATCH);
  await wait(20);
  textarea.value = MESSAGE.slice(0, 10);
  await wait(20);
  textarea.value = '';
  assert.equal(await watch.done, false);

  const second = chatWithMessages();
  second.textarea.value = MESSAGE;
  const closing = watchChatSent(second.page, MESSAGE, WATCH);
  await wait(20);
  second.textarea.remove(); // the chat panel was closed
  assert.equal(await closing.done, false);
});

test('cancel stops watching and gives up', async () => {
  const { page, list, textarea } = chatWithMessages();
  textarea.value = MESSAGE;
  const watch = watchChatSent(page, MESSAGE, { timeoutMs: 10000, intervalMs: 5 });
  watch.cancel();
  list.append(el('div', { 'data-message-id': 'late' }, [], MESSAGE));
  assert.equal(await watch.done, false);
  watch.cancel(); // idempotent
});

test('unexpected markup never throws out of the watcher', async () => {
  const broken = { querySelector() { throw new Error('boom'); }, querySelectorAll() { throw new Error('boom'); } };
  const watch = watchChatSent(broken, MESSAGE, WATCH);
  assert.equal(await watch.done, false);
  assert.equal(await watchChatSent(el('html', {}), '  ', WATCH).done, false, 'empty text');
});
