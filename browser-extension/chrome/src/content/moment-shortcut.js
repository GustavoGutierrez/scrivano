// In-page keyboard shortcut for "mark this moment" inside Meet. Pure (no chrome.*, no
// DOM queries) so `node --test` can import it.
//
// Ctrl+Alt+B (Mac: Ctrl+Option+B), matched on the physical key (`event.code`) so it
// works on any keyboard layout. Meet's documented shortcuts use Ctrl+Alt with M, H, C,
// P, T, K, J, S and I, plus Ctrl+D / Ctrl+E and single keys; B is free there. NOT
// verified against every Meet release or OS/window-manager binding: see AGENTS.md.

export const MARK_SHORTCUT_LABEL = 'Ctrl+Alt+B';

/** `true` for Ctrl+Alt+B with no other modifier, not auto-repeated, not composing. */
export function isMarkShortcut(event) {
  return Boolean(
    event &&
      event.ctrlKey &&
      event.altKey &&
      !event.shiftKey &&
      !event.metaKey &&
      event.code === 'KeyB' &&
      !event.repeat &&
      !event.isComposing,
  );
}

const TYPING_TAGS = ['INPUT', 'TEXTAREA', 'SELECT'];

/** `true` when the key went to something the person types in (chat box, fields). */
export function isTypingTarget(target) {
  if (!target) return false;
  if (target.isContentEditable) return true;
  if (TYPING_TAGS.includes(String(target.tagName || '').toUpperCase())) return true;
  const role = typeof target.getAttribute === 'function' ? target.getAttribute('role') : null;
  return role === 'textbox' || role === 'combobox';
}

/** The shortcut, pressed outside any text field. */
export function shouldMark(event) {
  return isMarkShortcut(event) && !isTypingTarget(event.target);
}
