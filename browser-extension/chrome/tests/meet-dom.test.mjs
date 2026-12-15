// meet-dom.js against a tiny fake DOM (no dependencies). It checks the fallback and
// degrade logic, not Meet's real markup (that needs a live call; see AGENTS.md).
import test from 'node:test';
import assert from 'node:assert/strict';

import { isInCall, readActiveSpeaker, readParticipants, readTitle, selectorHealth } from '../src/content/meet-dom.js';

// Supports the selector shapes used by meet-dom.js: `[attr]`, `[attr="v"]`,
// `tag[attr="v"]`, `.class`, `.a:not(.b)`, `[attr]:not([attr="v"])` and comma lists.
function matchesSimple(el, selector) {
  const not = /^(.*):not\((.*)\)$/.exec(selector);
  if (not) return matchesSimple(el, not[1]) && !matchesSimple(el, not[2]);
  const m = /^([a-z]*)(?:\[([\w-]+)(?:="([^"]*)")?\]|\.([\w-]+))$/.exec(selector);
  if (!m) throw new Error('unsupported selector ' + selector);
  const [, tag, attr, value, cls] = m;
  if (tag && el.tag !== tag) return false;
  if (cls) return el.classes.includes(cls);
  if (!(attr in el.attrs)) return false;
  return value === undefined || el.attrs[attr] === value;
}

function el(tag, attrs = {}, children = [], text = '') {
  const node = {
    tag,
    attrs,
    classes: (attrs.class || '').split(' ').filter(Boolean),
    children,
    get textContent() {
      return text + children.map((c) => c.textContent).join('');
    },
    getAttribute: (name) => (name in attrs ? attrs[name] : null),
    hasAttribute: (name) => name in attrs,
    descendants() {
      return children.flatMap((c) => [c, ...c.descendants()]);
    },
    querySelectorAll(selector) {
      const parts = selector.split(',').map((s) => s.trim());
      return this.descendants().filter((d) => parts.some((p) => matchesSimple(d, p)));
    },
    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || null;
    },
  };
  return node;
}

function doc(children, title = '') {
  const root = el('html', {}, children);
  root.title = title;
  return root;
}

function tile(name, { self = false, speaking = false, ring = true } = {}) {
  const parts = [el('span', { class: 'zWGUib' }, [], name)];
  if (ring) parts.push(el('div', { class: speaking ? 'IisKdb' : 'IisKdb gjg47c' }));
  const attrs = { 'data-participant-id': name };
  if (self) attrs['data-self-name'] = name;
  return el('div', attrs, parts);
}

test('detects the call and reads the other participants', () => {
  const page = doc([tile('Tú', { self: true }), tile('Ana'), tile('Bob'), tile('Ana')]);
  assert.ok(isInCall(page));
  assert.deepEqual(readParticipants(page), ['Ana', 'Bob']);
});

test('reads the remote active speaker, never yourself', () => {
  assert.equal(readActiveSpeaker(doc([tile('Ana'), tile('Bob', { speaking: true })])), 'Bob');
  assert.equal(readActiveSpeaker(doc([tile('Tú', { self: true, speaking: true }), tile('Ana')])), null);
  assert.equal(readActiveSpeaker(doc([tile('Ana'), tile('Bob')])), null, 'nobody speaks');
});

test('degrades to start/end only when the selectors break', () => {
  const lobby = doc([el('div', {}, [], 'Ready to join?')]);
  assert.equal(isInCall(lobby), false);
  assert.equal(readParticipants(lobby), null);
  assert.equal(readActiveSpeaker(lobby), undefined);
  // Tiles without any speaking marker: the speaker selector no longer works.
  const changed = doc([tile('Ana', { ring: false })]);
  assert.equal(readActiveSpeaker(changed), undefined);
  assert.deepEqual(selectorHealth(changed), { inCall: true, participants: true, speaker: false });
});

test('title from the page, never the bare code', () => {
  const titled = doc([el('div', { 'data-meeting-title': 'Weekly sync' })]);
  assert.equal(readTitle(titled, 'abc-defg-hij'), 'Weekly sync');
  assert.equal(readTitle(doc([], 'Meet - Planning'), 'abc-defg-hij'), 'Planning');
  assert.equal(readTitle(doc([], 'Meet – abc-defg-hij'), 'abc-defg-hij'), null);
  assert.equal(readTitle(doc([], 'Google Meet'), 'abc-defg-hij'), null);
});
