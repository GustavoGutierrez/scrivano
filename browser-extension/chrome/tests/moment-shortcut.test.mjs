import test from 'node:test';
import assert from 'node:assert/strict';

import { isMarkShortcut, isTypingTarget, MARK_SHORTCUT_LABEL, shouldMark } from '../src/content/moment-shortcut.js';

const key = (over = {}) => ({ ctrlKey: true, altKey: true, shiftKey: false, metaKey: false, code: 'KeyB', key: 'b', repeat: false, isComposing: false, target: null, ...over });
const node = (tagName, extra = {}) => ({ tagName, isContentEditable: false, getAttribute: () => null, ...extra });

test('Ctrl+Alt+B marks, on any keyboard layout, nothing else does', () => {
  assert.equal(MARK_SHORTCUT_LABEL, 'Ctrl+Alt+B');
  assert.ok(isMarkShortcut(key()));
  assert.ok(isMarkShortcut(key({ key: 'ب' })), 'physical key, not the character');
  for (const other of [
    key({ ctrlKey: false }),
    key({ altKey: false }),
    key({ shiftKey: true }),
    key({ metaKey: true }),
    key({ code: 'KeyM' }), // Meet: minimize video
    key({ code: 'KeyH' }), // Meet: raise hand
    key({ repeat: true }),
    key({ isComposing: true }),
    null,
  ]) {
    assert.ok(!isMarkShortcut(other), JSON.stringify(other));
  }
});

test('never while typing: inputs, text areas, selects, contenteditable and textboxes', () => {
  for (const target of [
    node('INPUT'),
    node('TEXTAREA'),
    node('SELECT'),
    node('DIV', { isContentEditable: true }),
    node('DIV', { getAttribute: (n) => (n === 'role' ? 'textbox' : null) }),
  ]) {
    assert.ok(isTypingTarget(target), target.tagName);
    assert.ok(!shouldMark(key({ target })));
  }
  assert.ok(!isTypingTarget(node('BUTTON')));
  assert.ok(!isTypingTarget(null));
  assert.ok(shouldMark(key({ target: node('BODY') })));
});
