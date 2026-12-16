// meet-dom.js against a tiny fake DOM (no dependencies). It checks the fallback and
// degrade logic, not Meet's real markup (that needs a live call; see AGENTS.md).
import test from 'node:test';
import assert from 'node:assert/strict';

import {
  isInCall,
  learnSelfNames,
  readActiveSpeakers,
  readParticipants,
  readPresentation,
  readTitle,
  selectorHealth,
} from '../src/content/meet-dom.js';

// Supports the selector shapes used by meet-dom.js: `[attr]`, `[attr="v"]`,
// `tag`, `tag[attr="v"]`, `.class`, `.a:not(.b)`, `[attr]:not([attr="v"])` and comma lists.
function matchesSimple(el, selector) {
  const not = /^(.*):not\((.*)\)$/.exec(selector);
  if (not) return matchesSimple(el, not[1]) && !matchesSimple(el, not[2]);
  if (/^[a-z]+$/.test(selector)) return el.tag === selector;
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

test('reads the remote active speakers, never yourself', () => {
  assert.deepEqual(readActiveSpeakers(doc([tile('Ana'), tile('Bob', { speaking: true })])), ['Bob']);
  assert.deepEqual(readActiveSpeakers(doc([tile('Tú', { self: true, speaking: true }), tile('Ana')])), []);
  assert.deepEqual(readActiveSpeakers(doc([tile('Ana'), tile('Bob')])), [], 'nobody speaks');
});

test('reads everyone speaking at once, in page order, without repeats', () => {
  const page = doc([
    tile('Tú', { self: true, speaking: true }),
    tile('Luis', { speaking: true }),
    tile('Ana'),
    tile('Marta', { speaking: true }),
    // Meet can show the same person twice (camera and screen share).
    tile('Luis', { speaking: true }),
  ]);
  assert.deepEqual(readActiveSpeakers(page), ['Luis', 'Marta']);
});

test('degrades to start/end only when the selectors break', () => {
  const lobby = doc([el('div', {}, [], 'Ready to join?')]);
  assert.equal(isInCall(lobby), false);
  assert.equal(readParticipants(lobby), null);
  assert.equal(readActiveSpeakers(lobby), undefined);
  // Tiles without any speaking marker: the speaker selector no longer works.
  const changed = doc([tile('Ana', { ring: false })]);
  assert.equal(readActiveSpeakers(changed), undefined);
  assert.deepEqual(selectorHealth(changed), { inCall: true, participants: true, speaker: false });
});

test('title from the page, never the bare code', () => {
  const titled = doc([el('div', { 'data-meeting-title': 'Weekly sync' })]);
  assert.equal(readTitle(titled, 'abc-defg-hij'), 'Weekly sync');
  assert.equal(readTitle(doc([], 'Meet - Planning'), 'abc-defg-hij'), 'Planning');
  assert.equal(readTitle(doc([], 'Meet – abc-defg-hij'), 'abc-defg-hij'), null);
  assert.equal(readTitle(doc([], 'Google Meet'), 'abc-defg-hij'), null);
});

// Markup seen in a live call (December 2026): the name is a `span.notranslate`, icons
// are `<i class="google-symbols notranslate">ligature</i>`, and your own tile has no
// `data-self-name` but carries the "Reframe" / "Backgrounds and effects" buttons (only
// rendered before joining or on hover).
function icon(ligature, cls = 'google-symbols notranslate') {
  return el('i', { class: cls, 'aria-hidden': 'true' }, [], ligature);
}

function liveTile(name, { selfButtons = false, speaking = false } = {}) {
  const parts = [];
  if (selfButtons) parts.push(el('button', {}, [icon('frame_person'), icon('visual_effects')]));
  parts.push(el('div', {}, [el('span', { class: 'notranslate' }, [], name)]));
  parts.push(el('div', { class: speaking ? 'IisKdb GF8M7d' : 'IisKdb GF8M7d gjg47c' }));
  parts.push(icon('devices', 'google-material-icons notranslate'));
  return el('div', { 'data-participant-id': 'spaces/x/devices/' + name }, parts);
}

test('reads the name, never an icon ligature', () => {
  const page = doc([liveTile('Me Myself', { selfButtons: true }), liveTile('Ana Pérez')]);
  assert.deepEqual(readParticipants(page), ['Ana Pérez']);
});

test('remembers your own name once your tile shows its own controls', () => {
  const lobby = doc([liveTile('Me Myself', { selfButtons: true })]);
  const selfNames = learnSelfNames(lobby, new Set());
  assert.deepEqual([...selfNames], ['Me Myself']);
  // In the call your tile no longer shows those buttons.
  const call = doc([liveTile('Me Myself', { speaking: true }), liveTile('Ana Pérez')]);
  assert.deepEqual(readParticipants(call, selfNames), ['Ana Pérez']);
  assert.deepEqual(readActiveSpeakers(call, selfNames), [], 'only you are speaking');
  const anaSpeaks = doc([liveTile('Me Myself'), liveTile('Ana Pérez', { speaking: true })]);
  assert.deepEqual(readActiveSpeakers(anaSpeaks, selfNames), ['Ana Pérez']);
  const both = doc([
    liveTile('Me Myself', { speaking: true }),
    liveTile('Ana Pérez', { speaking: true }),
    liveTile('Luis', { speaking: true }),
  ]);
  assert.deepEqual(readActiveSpeakers(both, selfNames), ['Ana Pérez', 'Luis']);
});

test('alone in the call is not a broken selector', () => {
  const selfNames = new Set(['Me Myself']);
  const alone = doc([el('div', { 'data-participant-id': 'me' }, [el('span', { class: 'notranslate' }, [], 'Me Myself')])]);
  assert.deepEqual(readActiveSpeakers(alone, selfNames), []);
  assert.deepEqual(selectorHealth(alone, selfNames), { inCall: true, participants: true, speaker: true });
});

// Presentation (screen sharing) candidates: NOT verified in a live call yet.
test('reads who presents from a "(Presentation)" tile, in English or Spanish', () => {
  assert.deepEqual(readPresentation(doc([tile('Ana'), tile('Ana (Presentation)')])), {
    presenting: true,
    presenter: 'Ana',
  });
  assert.deepEqual(readPresentation(doc([tile('Luis Gómez (presentación)')])), {
    presenting: true,
    presenter: 'Luis Gómez',
  });
  assert.deepEqual(readPresentation(doc([tile('Ana'), tile('Bob')])), { presenting: false, presenter: null });
});

test('your own presentation names you when your name is known, else nobody in particular', () => {
  const banner = el('div', { role: 'status' }, [], 'You are presenting to everyone');
  assert.deepEqual(readPresentation(doc([tile('Ana'), banner]), new Set(['Me'])), {
    presenting: true,
    presenter: 'Me',
  });
  const es = el('div', { role: 'status' }, [], 'Estás presentando a todos');
  assert.deepEqual(readPresentation(doc([tile('Ana'), es])), { presenting: true, presenter: null });
  // "You (Presentation)" is your own tile too.
  assert.deepEqual(readPresentation(doc([tile('You (Presentation)')]), new Set(['Me'])), {
    presenting: true,
    presenter: 'Me',
  });
});

test('presentation reading fails soft: a broken page reads as nobody presenting', () => {
  const broken = { querySelectorAll() { throw new Error('boom'); }, querySelector() { throw new Error('boom'); } };
  assert.deepEqual(readPresentation(broken), { presenting: false, presenter: null });
  assert.deepEqual(readPresentation(doc([])), { presenting: false, presenter: null });
});
