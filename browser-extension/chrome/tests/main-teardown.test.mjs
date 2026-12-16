// content/main.js with fake browser globals: once the extension context is invalidated
// (reload or auto-update with the Meet tab open) the script tears itself down exactly
// once and never calls the runtime again, and no error escapes.
import test from 'node:test';
import assert from 'node:assert/strict';

test('an orphaned content script stops once and stays quiet', async () => {
  const calls = { send: 0, i18n: 0, intervalsCleared: 0, disconnects: 0, removed: [] };
  let alive = true;
  const intervals = [];
  const fakeDoc = {
    title: 'Meet',
    documentElement: {},
    body: null,
    querySelector: () => null,
    querySelectorAll: () => [],
    createElement: () => ({ style: {} }),
  };
  globalThis.document = fakeDoc;
  globalThis.location = { href: 'https://meet.google.com/abc-defg-hij' };
  globalThis.window = {
    addEventListener() {},
    removeEventListener: (name) => calls.removed.push(name),
  };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {
      calls.disconnects++;
    }
  };
  const realSetInterval = globalThis.setInterval;
  const realClearInterval = globalThis.clearInterval;
  globalThis.setInterval = (fn) => {
    intervals.push(fn);
    return intervals.length;
  };
  globalThis.clearInterval = () => calls.intervalsCleared++;
  const runtime = {
    get id() {
      return alive ? 'fengdkpabpjfamabjklednejcjoabhaa' : undefined;
    },
    sendMessage() {
      calls.send++;
      if (!alive) throw new Error('Extension context invalidated.');
      return Promise.resolve({ status: { app_running: true, recording: false, features: [] } });
    },
    onMessage: { addListener() {} },
  };
  globalThis.chrome = {
    runtime,
    i18n: {
      getMessage: (key) => {
        calls.i18n++;
        return key;
      },
    },
  };
  try {
    await import('../src/content/main.js');
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.ok(calls.send >= 1, 'get_status was sent while alive');

    alive = false; // the extension was reloaded
    const before = calls.send;
    assert.doesNotThrow(() => intervals[0]()); // a tick of the orphaned script
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(calls.intervalsCleared, 1);
    assert.equal(calls.disconnects, 1);
    assert.deepEqual(calls.removed, ['pagehide', 'keydown']);
    // Later ticks do nothing and never reach the runtime.
    const after = calls.send;
    for (let i = 0; i < 3; i++) intervals[0]();
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(calls.send, after);
    assert.ok(after <= before + 1, 'at most the call that found the context dead');
    assert.equal(calls.intervalsCleared, 1, 'torn down once');
  } finally {
    globalThis.setInterval = realSetInterval;
    globalThis.clearInterval = realClearInterval;
  }
});
