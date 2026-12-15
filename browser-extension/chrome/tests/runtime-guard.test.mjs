// runtime-guard.js with a fake `chrome.runtime`. When the extension is reloaded or
// auto-updated, the old content script keeps running in open Meet tabs and every call
// to the runtime throws "Extension context invalidated" (synchronously).
import test from 'node:test';
import assert from 'node:assert/strict';

import { isContextAlive, isInvalidation, safeCall, safeSend } from '../src/content/runtime-guard.js';

const INVALIDATED = 'Extension context invalidated.';

function fakeRuntime(behaviour) {
  const sent = [];
  return {
    id: 'fengdkpabpjfamabjklednejcjoabhaa',
    sent,
    sendMessage(message) {
      sent.push(message);
      return behaviour(message);
    },
  };
}

function counter() {
  const calls = { n: 0 };
  return [calls, () => calls.n++];
}

test('a live runtime sends and returns the reply', async () => {
  const runtime = fakeRuntime(() => Promise.resolve({ status: 'ok' }));
  const [dead, onDead] = counter();
  assert.ok(isContextAlive(runtime));
  assert.deepEqual(await safeSend(runtime, { kind: 'get_status' }, onDead), { status: 'ok' });
  assert.deepEqual(runtime.sent, [{ kind: 'get_status' }]);
  assert.equal(dead.n, 0);
});

test('a synchronous throw kills the context once and never escapes', async () => {
  const runtime = fakeRuntime(() => {
    throw new Error(INVALIDATED);
  });
  const [dead, onDead] = counter();
  const result = safeSend(runtime, { kind: 'meet_event' }, onDead);
  assert.equal(await result, undefined);
  assert.equal(dead.n, 1);
});

test('a rejected promise with the invalidation error kills the context', async () => {
  const runtime = fakeRuntime(() => Promise.reject(new Error(INVALIDATED)));
  const [dead, onDead] = counter();
  assert.equal(await safeSend(runtime, { kind: 'meet_event' }, onDead), undefined);
  assert.equal(dead.n, 1);
});

test('a runtime without id is dead and nothing is sent', async () => {
  const runtime = fakeRuntime(() => Promise.resolve());
  delete runtime.id;
  const [dead, onDead] = counter();
  assert.equal(isContextAlive(runtime), false);
  assert.equal(isContextAlive(undefined), false);
  assert.equal(await safeSend(runtime, { kind: 'x' }, onDead), undefined);
  assert.deepEqual(runtime.sent, []);
  assert.equal(dead.n, 1);
  assert.equal(await safeSend(undefined, { kind: 'x' }, onDead), undefined);
  assert.equal(dead.n, 2);
});

test('unrelated failures do not kill the context', async () => {
  const runtime = fakeRuntime(() =>
    Promise.reject(new Error('Could not establish connection. Receiving end does not exist.')),
  );
  const [dead, onDead] = counter();
  assert.equal(await safeSend(runtime, { kind: 'x' }, onDead), undefined);
  const throwing = fakeRuntime(() => {
    throw new TypeError('boom');
  });
  assert.equal(await safeSend(throwing, { kind: 'x' }, onDead), undefined);
  assert.equal(dead.n, 0);
});

test('safeCall guards any other runtime call (i18n, listeners)', () => {
  const [dead, onDead] = counter();
  assert.equal(safeCall(() => 'Recording', onDead, ''), 'Recording');
  assert.equal(
    safeCall(
      () => {
        throw new Error(INVALIDATED);
      },
      onDead,
      'fallback',
    ),
    'fallback',
  );
  assert.equal(dead.n, 1);
  assert.equal(safeCall(() => { throw new Error('other'); }, onDead, 0), 0);
  assert.equal(dead.n, 1);
  assert.ok(isInvalidation(new Error(INVALIDATED)));
  assert.ok(isInvalidation('Extension context invalidated'));
  assert.equal(isInvalidation(new Error('other')), false);
  assert.equal(isInvalidation(null), false);
});
