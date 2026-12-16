// scrivano-pill.js with a minimal fake document and window (no dependencies).
import test from 'node:test';
import assert from 'node:assert/strict';

import { ATTENTION_MS, createScrivanoPill, formatElapsed } from '../src/content/scrivano-pill.js';

function fakeDoc(size = { width: 200, height: 40 }) {
  const make = (tag, ns) => {
    const node = {
      tag,
      ns,
      style: {},
      attrs: {},
      children: [],
      parent: null,
      listeners: {},
      textContent: '',
      hidden: false,
      disabled: false,
      open: false,
      get isConnected() {
        let up = node;
        while (up.parent) up = up.parent;
        return up.tag === 'body';
      },
      append(...kids) {
        for (const kid of kids) {
          kid.parent = node;
          node.children.push(kid);
        }
      },
      appendChild(kid) {
        node.append(kid);
        return kid;
      },
      remove() {
        if (!node.parent) return;
        node.parent.children = node.parent.children.filter((c) => c !== node);
        node.parent = null;
      },
      setAttribute(name, value) {
        node.attrs[name] = String(value);
      },
      removeAttribute(name) {
        delete node.attrs[name];
      },
      addEventListener(type, fn) {
        node.listeners[type] = fn;
      },
      setPointerCapture() {},
      getBoundingClientRect: () => ({ ...size }),
      attachShadow(options) {
        const root = make('#shadow');
        root.mode = options.mode;
        root.parent = node;
        node.shadow = root;
        return root;
      },
    };
    return node;
  };
  return { body: make('body'), createElement: (tag) => make(tag), createElementNS: (ns, tag) => make(tag, ns) };
}

function fakeWindow(width = 1000, height = 800, reducedMotion = false) {
  const listeners = {};
  return {
    innerWidth: width,
    innerHeight: height,
    listeners,
    addEventListener: (type, fn) => (listeners[type] = fn),
    removeEventListener: (type) => delete listeners[type],
    matchMedia: (query) => ({ matches: reducedMotion && query.includes('reduce') }),
  };
}

const LABELS = {
  region: 'Scrivano',
  recording: 'Recording',
  recordingFor: (time) => `Recording · ${time}`,
  expand: 'Show Scrivano',
  collapse: 'Hide',
  mark: 'Mark moment',
  kinds: { decision: 'Decision', task: 'Task', important: 'Important' },
  marked: (kind) => `Marked: ${kind}`,
  failed: 'Could not mark',
  shortcut: 'Shortcut: Ctrl+Alt+B',
  notify: 'Notify in chat',
  noticePending: 'Notice pending',
  dismiss: 'Got it',
  responsibilityShort: 'You must tell participants.',
  responsibilityMore: 'Your responsibility',
  responsibilityFull: 'Full responsibility text.',
};

function walk(node, out = []) {
  out.push(node);
  for (const child of node.children) walk(child, out);
  if (node.shadow) walk(node.shadow, out);
  return out;
}
function visible(node) {
  for (let up = node; up; up = up.parent) if (up.hidden) return false;
  return true;
}
const part = (doc, name) => walk(doc.body).find((n) => n.attrs['data-part'] === name);
const buttons = (doc) => walk(doc.body).filter((n) => n.tag === 'button' && visible(n));
const byText = (doc, text) => buttons(doc).find((b) => b.textContent === text);
const toggle = (doc) => part(doc, 'toggle');
const expanded = (doc) => toggle(doc).attrs['aria-expanded'] === 'true';

function setup(options = {}) {
  const doc = fakeDoc(options.size);
  const win = options.win || fakeWindow();
  const timers = [];
  const saved = [];
  const calls = { marks: [], notify: 0, dismiss: 0 };
  const pill = createScrivanoPill(doc, {
    labels: LABELS,
    win,
    onMark: (kind) => {
      calls.marks.push(kind);
      return options.markOk ?? true;
    },
    onNotify: () => {
      calls.notify++;
      return options.notify ? options.notify() : Promise.resolve();
    },
    onDismiss: () => calls.dismiss++,
    storage: {
      load: () => Promise.resolve(options.stored ?? null),
      save: (position) => saved.push(position),
    },
    setTimer: (fn, ms) => {
      const timer = { fn, ms, cleared: false };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => {
      if (timer) timer.cleared = true;
    },
  });
  const fire = (ms) => {
    for (const t of timers.filter((t) => t.ms === ms && !t.cleared)) {
      t.cleared = true;
      t.fn();
    }
  };
  return { doc, win, pill, timers, saved, calls, fire };
}

test('formatElapsed shows minutes and seconds, hours when needed', () => {
  assert.equal(formatElapsed(0), '0:00');
  assert.equal(formatElapsed(754_000), '12:34');
  assert.equal(formatElapsed(3_723_000), '1:02:03');
  assert.equal(formatElapsed(-5), '0:00');
});

test('one region in a closed shadow root, only while recording, collapsed with the time', () => {
  const { doc, pill, fire } = setup();
  pill.update({ recording: false });
  assert.equal(doc.body.children.length, 0);
  pill.update({ recording: true, since: 1_000, canMark: true, now: 1_000 + 754_000 });
  assert.equal(doc.body.children.length, 1, 'a single floating element');
  const [host] = doc.body.children;
  assert.equal(host.shadow.mode, 'closed');
  const region = part(doc, 'region');
  assert.equal(region.attrs.role, 'region');
  assert.equal(region.attrs['aria-label'], 'Scrivano');
  assert.ok(walk(doc.body).some((n) => n.tag === 'svg'), 'the Scrivano mark');
  assert.equal(part(doc, 'status').textContent, 'Recording · 12:34');
  pill.tick(1_000 + 755_000);
  assert.equal(part(doc, 'status').textContent, 'Recording · 12:35');
  pill.update({ recording: true, since: null, canMark: true });
  assert.equal(part(doc, 'status').textContent, 'Recording', 'no time when unknown');
  assert.ok(walk(doc.body).some((n) => n.attrs['aria-live'] === 'polite'));
  fire(ATTENTION_MS);
  assert.equal(expanded(doc), false);
  pill.update({ recording: false });
  assert.equal(doc.body.children.length, 0);
});

test('the toggle expands and collapses; the expanded panel has every control', () => {
  const { doc, pill, fire } = setup();
  pill.update({ recording: true, canMark: true });
  fire(ATTENTION_MS);
  assert.equal(expanded(doc), false);
  assert.equal(byText(doc, 'Mark moment'), undefined, 'collapsed: no controls');
  toggle(doc).listeners.click();
  assert.equal(expanded(doc), true);
  for (const text of ['Mark moment', 'Decision', 'Task', 'Important', 'Notify in chat', 'Got it', 'Hide']) {
    assert.ok(byText(doc, text), text);
  }
  const texts = walk(doc.body).filter(visible).map((n) => n.textContent);
  assert.ok(texts.includes('Shortcut: Ctrl+Alt+B'));
  assert.ok(texts.includes('Notice pending'));
  assert.ok(texts.includes('You must tell participants.'));
  const details = walk(doc.body).find((n) => n.tag === 'details');
  assert.ok(walk(details).some((n) => n.textContent === 'Full responsibility text.'));
  byText(doc, 'Hide').listeners.click();
  assert.equal(expanded(doc), false);
});

test('recording start draws attention for a while, then collapses; the badge stays', () => {
  const { doc, pill, fire, calls } = setup();
  pill.update({ recording: true, canMark: true });
  assert.equal(expanded(doc), true, 'auto-expanded: the notice was not sent yet');
  assert.ok(visible(part(doc, 'badge')));
  fire(ATTENTION_MS);
  assert.equal(expanded(doc), false);
  assert.ok(visible(part(doc, 'badge')), 'collapsed but still pending');
  toggle(doc).listeners.click();
  byText(doc, 'Got it').listeners.click();
  assert.equal(calls.dismiss, 1);
  assert.equal(visible(part(doc, 'badge')), false);
  assert.equal(byText(doc, 'Got it'), undefined);
});

test('touching the panel during attention keeps it open', () => {
  const { doc, pill, fire } = setup();
  pill.update({ recording: true, canMark: true });
  part(doc, 'region').listeners.pointerdown();
  fire(ATTENTION_MS);
  assert.equal(expanded(doc), true);
});

test('late joiners re-open the panel with their names and bring the badge back', () => {
  const { doc, pill, fire, calls } = setup();
  pill.update({ recording: true, canMark: true });
  fire(ATTENTION_MS);
  toggle(doc).listeners.click();
  byText(doc, 'Got it').listeners.click();
  toggle(doc).listeners.click();
  assert.equal(expanded(doc), false);
  pill.remind('Ana joined after the notice.');
  assert.equal(expanded(doc), true);
  assert.equal(part(doc, 'notice').textContent, 'Ana joined after the notice.');
  assert.ok(visible(part(doc, 'badge')));
  fire(ATTENTION_MS);
  assert.equal(expanded(doc), false);
  toggle(doc).listeners.click();
  byText(doc, 'Got it').listeners.click();
  assert.equal(calls.dismiss, 2, 'dismissing updates the baseline again');
});

test('mark buttons send the right kind and announce it', () => {
  const { doc, pill, calls } = setup();
  pill.update({ recording: true, canMark: true });
  byText(doc, 'Mark moment').listeners.click();
  byText(doc, 'Decision').listeners.click();
  byText(doc, 'Task').listeners.click();
  byText(doc, 'Important').listeners.click();
  assert.deepEqual(calls.marks, ['none', 'decision', 'task', 'important']);
  assert.equal(part(doc, 'live').textContent, 'Marked: Important');
  assert.equal(pill.mark('urgent'), false);
  assert.equal(pill.mark('none'), true, 'the keyboard shortcut works collapsed too');
});

test('a failed mark says so; without the app feature there is nothing to mark', () => {
  const failing = setup({ markOk: false });
  failing.pill.update({ recording: true, canMark: true });
  assert.equal(failing.pill.mark('task'), false);
  assert.equal(part(failing.doc, 'live').textContent, 'Could not mark');
  const old = setup();
  old.pill.update({ recording: true, canMark: false });
  assert.equal(byText(old.doc, 'Mark moment'), undefined);
  assert.equal(old.pill.mark('none'), false);
  assert.deepEqual(old.calls.marks, []);
});

test('notify in chat runs once at a time and the notice text follows its state', async () => {
  let finish;
  const { doc, pill, calls } = setup({ notify: () => new Promise((resolve) => (finish = resolve)) });
  pill.update({ recording: true, canMark: true });
  const button = byText(doc, 'Notify in chat');
  button.listeners.click();
  button.listeners.click();
  assert.equal(calls.notify, 1);
  assert.equal(button.disabled, true);
  finish();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(button.disabled, false);
  pill.setNotice('Message ready: press Send', { pending: true });
  assert.equal(part(doc, 'notice').textContent, 'Message ready: press Send');
  assert.ok(visible(part(doc, 'badge')));
  pill.setNotice('Notice sent 10:03', { pending: false });
  assert.equal(part(doc, 'notice').textContent, 'Notice sent 10:03');
  assert.equal(visible(part(doc, 'badge')), false);
  assert.equal(part(doc, 'live').textContent, 'Notice sent 10:03');
});

test('dragging moves it inside the viewport, saves the position and is not a click', async () => {
  const { doc, pill, saved, fire } = setup();
  pill.update({ recording: true, canMark: true });
  fire(ATTENTION_MS);
  await new Promise((resolve) => setTimeout(resolve, 0));
  const [host] = doc.body.children;
  // Default: bottom-left, above Meet's control bar.
  assert.equal(host.style.left, '16px');
  assert.ok(parseFloat(host.style.top) <= 800 - 40 - 80, host.style.top);
  const handle = toggle(doc);
  handle.listeners.pointerdown({ button: 0, clientX: 30, clientY: 700, pointerId: 1 });
  handle.listeners.pointermove({ clientX: 5000, clientY: -5000, pointerId: 1 });
  handle.listeners.pointerup({ clientX: 5000, clientY: -5000, pointerId: 1 });
  assert.equal(host.style.left, `${1000 - 200 - 8}px`, 'clamped to the right edge');
  assert.equal(host.style.top, '8px', 'clamped to the top');
  assert.deepEqual(saved.at(-1), { x: 1000 - 200 - 8, y: 8 });
  handle.listeners.click();
  assert.equal(expanded(doc), false, 'the drag did not toggle');
  handle.listeners.click();
  assert.equal(expanded(doc), true, 'a plain click does');
});

test('a stored position is restored, clamped, and follows window resizes', async () => {
  const win = fakeWindow(1000, 800);
  const { doc, pill } = setup({ win, stored: { x: 900, y: 300 } });
  pill.update({ recording: true, canMark: true });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const [host] = doc.body.children;
  assert.equal(host.style.left, `${1000 - 200 - 8}px`);
  assert.equal(host.style.top, '300px');
  win.innerWidth = 500;
  win.innerHeight = 200;
  win.listeners.resize();
  assert.equal(host.style.left, `${500 - 200 - 8}px`);
  assert.equal(host.style.top, `${200 - 40 - 8}px`);
});

test('invalid stored positions are ignored', async () => {
  const { doc, pill } = setup({ stored: { x: 'evil', y: null } });
  pill.update({ recording: true, canMark: true });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(doc.body.children[0].style.left, '16px');
});

test('reduced motion: no transitions at all', () => {
  const calm = setup({ win: fakeWindow(1000, 800, true) });
  calm.pill.update({ recording: true, canMark: true });
  assert.ok(walk(calm.doc.body).every((n) => !n.style.transition));
  const moving = setup();
  moving.pill.update({ recording: true, canMark: true });
  assert.ok(walk(moving.doc.body).some((n) => n.style.transition));
});

test('focus shows a visible ring', () => {
  const { doc, pill } = setup();
  pill.update({ recording: true, canMark: true });
  const handle = toggle(doc);
  handle.listeners.focus();
  assert.match(handle.style.outline, /#63EDB3/i);
  handle.listeners.blur();
  assert.equal(handle.style.outline, 'none');
});

test('destroy removes everything for good (extension reload)', () => {
  const { doc, win, pill, calls } = setup();
  pill.update({ recording: true, canMark: true });
  assert.ok(win.listeners.resize);
  pill.destroy();
  assert.equal(doc.body.children.length, 0);
  assert.equal(win.listeners.resize, undefined);
  pill.update({ recording: true, canMark: true });
  pill.remind('late');
  assert.equal(pill.mark('none'), false);
  assert.equal(doc.body.children.length, 0);
  assert.deepEqual(calls.marks, []);
});
