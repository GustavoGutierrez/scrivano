// Every call from the content script to the extension runtime goes through here. When
// the extension is reloaded or auto-updated, the old content script keeps running in
// open Meet tabs, and `chrome.runtime.sendMessage` then THROWS synchronously ("Extension
// context invalidated"); `.catch()` alone does not see that. Pure: the runtime object is
// passed in, so `node --test` can use a fake one.

const INVALIDATED = 'Extension context invalidated';

/** `true` while the extension that injected this script is still loaded. */
export function isContextAlive(runtime) {
  try {
    return Boolean(runtime && runtime.id);
  } catch {
    return false;
  }
}

/** `true` for the error the runtime raises once this script is orphaned. */
export function isInvalidation(error) {
  if (!error) return false;
  const message = typeof error === 'string' ? error : error.message;
  return typeof message === 'string' && message.includes(INVALIDATED);
}

/**
 * `runtime.sendMessage(message)`, never throwing or rejecting: resolves with the reply,
 * or `undefined` on failure. Calls `onDead` (once per call) when the context is gone.
 * Other failures (no receiver yet, …) are ignored.
 */
export function safeSend(runtime, message, onDead) {
  if (!isContextAlive(runtime)) {
    onDead();
    return Promise.resolve(undefined);
  }
  const failed = (error) => {
    if (isInvalidation(error) || !isContextAlive(runtime)) onDead();
    return undefined;
  };
  try {
    return Promise.resolve(runtime.sendMessage(message)).catch(failed);
  } catch (error) {
    return Promise.resolve(failed(error));
  }
}

/** `fn()`, or `fallback` when it throws (calling `onDead` if the context is gone). */
export function safeCall(fn, onDead, fallback) {
  try {
    return fn();
  } catch (error) {
    if (isInvalidation(error)) onDead();
    return fallback;
  }
}
