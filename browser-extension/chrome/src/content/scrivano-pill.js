// The Scrivano panel inside Meet: ONE floating element, shown only while Scrivano records
// this call. Collapsed it is a pill (the Scrivano mark, a red recording dot, "Recording ·
// 12:34" and an amber badge while the participants were not told yet); expanded it holds
// "Mark moment" and its kinds, "Notify in chat" with the notice state, and the
// responsibility note. Recording start and people who join later open it for a few
// seconds (ATTENTION_MS) and it collapses again by itself.
//
// Built with DOM APIs and textContent only (no HTML strings), inside a closed shadow
// root, styled through the CSSOM (not blocked by the page's CSP). It can be dragged
// anywhere inside the window; only its position is stored (through `storage`).

import { BRAND } from './brand.js';
import { createBrandMark } from './brand-mark.js';

export const ATTENTION_MS = 8000;
const KINDS = ['decision', 'task', 'important'];
const MARGIN = 8;
const DEFAULT_LEFT = 16;
// Above Meet's bottom control bar, so none of Meet's buttons are covered.
const DEFAULT_BOTTOM = 96;
const DRAG_THRESHOLD = 4;

/** `ms` as "m:ss" (or "h:mm:ss"). */
export function formatElapsed(ms) {
  const total = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, '0');
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, '0')}:${seconds}` : `${minutes}:${seconds}`;
}

function validPosition(value) {
  return (
    value !== null &&
    typeof value === 'object' &&
    Number.isFinite(value.x) &&
    Number.isFinite(value.y)
  );
}

function style(element, rules) {
  Object.assign(element.style, rules);
  return element;
}

const VISUALLY_HIDDEN = {
  position: 'absolute',
  width: '1px',
  height: '1px',
  overflow: 'hidden',
  clip: 'rect(0 0 0 0)',
  whiteSpace: 'nowrap',
};

/**
 * Options:
 * - `labels`: `{ region, recording, recordingFor(time), expand, collapse, mark,
 *   kinds: {decision, task, important}, marked(kindLabel), failed, shortcut, notify,
 *   noticePending, dismiss, responsibilityShort, responsibilityMore, responsibilityFull }`
 * - `onMark(kind)` → `true` when sent; `onNotify()` → promise (state comes back through
 *   `setNotice`); `onDismiss()` → the people in the call now count as told.
 * - `storage`: `{ load() → Promise<{x, y} | null>, save({x, y}) }`.
 * - `win`: the window (size, resize events, prefers-reduced-motion).
 * - `setTimer` / `clearTimer` / `now`: injectable for tests.
 */
export function createScrivanoPill(doc, options) {
  const { labels, onMark, onNotify, onDismiss, storage, win } = options;
  const setTimer = options.setTimer || ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = options.clearTimer || ((timer) => clearTimeout(timer));
  const clock = options.now || (() => Date.now());
  const reducedMotion = Boolean(
    win && win.matchMedia && win.matchMedia('(prefers-reduced-motion: reduce)').matches,
  );

  let host = null;
  let parts = null;
  let destroyed = false;
  let shown = false;
  let expanded = false;
  let canMark = false;
  let since = null;
  let pending = false;
  let noticeText = '';
  let attentionTimer = null;
  let pinned = false;
  let notifying = false;
  // Stored position (top-left of the panel), `null`: the default.
  let stored = null;
  let drag = null;
  let suppressClick = false;
  let listeningResize = false;

  // ---- building -------------------------------------------------------------------

  function focusRing(element) {
    element.addEventListener('focus', () => {
      let keyboard = true;
      try {
        if (typeof element.matches === 'function') keyboard = element.matches(':focus-visible');
      } catch {
        keyboard = true;
      }
      if (keyboard) {
        element.style.outline = `2px solid ${BRAND.focus}`;
        element.style.outlineOffset = '2px';
      }
    });
    element.addEventListener('blur', () => {
      element.style.outline = 'none';
    });
    element.style.outline = 'none';
  }

  function button(text, kind) {
    const colors = {
      primary: { background: BRAND.action, color: BRAND.onAction, border: 'none', hover: BRAND.actionHover },
      secondary: {
        background: 'transparent',
        color: BRAND.text,
        border: `1px solid ${BRAND.action}`,
        hover: BRAND.surfaceHover,
      },
      ghost: { background: 'transparent', color: BRAND.text, border: 'none', hover: BRAND.surfaceHover },
    }[kind];
    const element = style(doc.createElement('button'), {
      flex: 'none',
      minHeight: '32px',
      padding: '0 12px',
      borderRadius: '8px',
      font: 'inherit',
      cursor: 'pointer',
      background: colors.background,
      color: colors.color,
      border: colors.border,
    });
    element.type = 'button';
    element.textContent = text;
    element.addEventListener('pointerenter', () => {
      if (!element.disabled) element.style.background = colors.hover;
    });
    element.addEventListener('pointerleave', () => {
      element.style.background = colors.background;
    });
    focusRing(element);
    return element;
  }

  function show(element, visible, display) {
    element.hidden = !visible;
    element.style.display = visible ? display : 'none';
  }

  function build() {
    host = doc.createElement('div');
    style(host, { position: 'fixed', left: `${DEFAULT_LEFT}px`, top: `${MARGIN}px`, zIndex: '2147483647' });
    const root = host.attachShadow({ mode: 'closed' });

    const region = style(doc.createElement('div'), {
      display: 'flex',
      flexDirection: 'column',
      maxWidth: '360px',
      background: BRAND.surface,
      color: BRAND.text,
      border: `1px solid ${BRAND.border}`,
      borderRadius: '999px',
      font: BRAND.font,
      boxShadow: '0 4px 16px rgba(0,0,0,0.35)',
    });
    region.setAttribute('role', 'region');
    region.setAttribute('aria-label', labels.region);
    region.setAttribute('data-part', 'region');
    region.addEventListener('pointerdown', () => {
      pinned = true;
    });
    region.addEventListener('focusin', () => {
      pinned = true;
    });

    // Header: the toggle (and drag handle).
    const toggle = style(doc.createElement('button'), {
      display: 'flex',
      alignItems: 'center',
      gap: '8px',
      minHeight: '36px',
      padding: '4px 14px 4px 6px',
      border: 'none',
      borderRadius: '999px',
      background: 'transparent',
      color: BRAND.text,
      font: 'inherit',
      cursor: 'grab',
      touchAction: 'none',
      userSelect: 'none',
    });
    toggle.type = 'button';
    toggle.setAttribute('data-part', 'toggle');
    toggle.setAttribute('title', labels.expand);
    focusRing(toggle);
    const dot = style(doc.createElement('span'), {
      width: '10px',
      height: '10px',
      borderRadius: '50%',
      background: BRAND.recording,
      flex: 'none',
    });
    dot.setAttribute('aria-hidden', 'true');
    const status = doc.createElement('span');
    status.setAttribute('data-part', 'status');
    const badge = style(doc.createElement('span'), {
      width: '10px',
      height: '10px',
      borderRadius: '50%',
      background: BRAND.warning,
      flex: 'none',
      position: 'relative',
    });
    badge.setAttribute('data-part', 'badge');
    badge.setAttribute('title', labels.noticePending);
    const badgeText = style(doc.createElement('span'), VISUALLY_HIDDEN);
    badgeText.textContent = labels.noticePending;
    badge.append(badgeText);
    toggle.append(createBrandMark(doc, 22), dot, status, badge);
    toggle.addEventListener('click', () => {
      if (suppressClick) {
        suppressClick = false;
        return;
      }
      pinned = true;
      setExpanded(!expanded);
    });
    toggle.addEventListener('pointerdown', onPointerDown);
    toggle.addEventListener('pointermove', onPointerMove);
    toggle.addEventListener('pointerup', onPointerUp);
    toggle.addEventListener('pointercancel', onPointerUp);

    // Expanded content.
    const content = style(doc.createElement('div'), {
      flexDirection: 'column',
      gap: '12px',
      padding: '4px 12px 12px',
    });
    if (!reducedMotion) content.style.transition = 'opacity 150ms ease';

    const markSection = style(doc.createElement('div'), { flexDirection: 'column', gap: '6px' });
    const markRow = style(doc.createElement('div'), { display: 'flex', flexWrap: 'wrap', gap: '8px' });
    const markButton = button(labels.mark, 'primary');
    markButton.setAttribute('aria-keyshortcuts', 'Control+Alt+B');
    markButton.addEventListener('click', () => api.mark('none'));
    markRow.append(markButton);
    for (const kind of KINDS) {
      const kindButton = button(labels.kinds[kind], 'secondary');
      kindButton.addEventListener('click', () => api.mark(kind));
      markRow.append(kindButton);
    }
    const shortcut = style(doc.createElement('span'), { font: BRAND.smallFont, color: BRAND.textSecondary });
    shortcut.textContent = labels.shortcut;
    markSection.append(markRow, shortcut);

    const noticeSection = style(doc.createElement('div'), {
      display: 'flex',
      flexDirection: 'column',
      gap: '6px',
      paddingTop: '8px',
      borderTop: `1px solid ${BRAND.border}`,
    });
    const notice = doc.createElement('span');
    notice.setAttribute('data-part', 'notice');
    const noticeRow = style(doc.createElement('div'), { display: 'flex', flexWrap: 'wrap', gap: '8px' });
    const notifyButton = button(labels.notify, 'secondary');
    notifyButton.addEventListener('click', async () => {
      if (notifying) return;
      notifying = true;
      notifyButton.disabled = true;
      notifyButton.style.opacity = '0.6';
      try {
        await onNotify();
      } catch {
        // onNotify reports its own failures through setNotice; keep the panel usable.
      } finally {
        notifying = false;
        notifyButton.disabled = false;
        notifyButton.style.opacity = '';
      }
    });
    const dismissButton = button(labels.dismiss, 'ghost');
    dismissButton.addEventListener('click', () => {
      pending = false;
      noticeText = '';
      try {
        onDismiss();
      } catch {
        // A failing listener must not keep the notice pending on screen.
      }
      render();
    });
    noticeRow.append(notifyButton, dismissButton);
    noticeSection.append(notice, noticeRow);

    const responsibility = style(doc.createElement('div'), {
      display: 'flex',
      flexDirection: 'column',
      gap: '4px',
      paddingTop: '8px',
      borderTop: `1px solid ${BRAND.border}`,
      font: BRAND.smallFont,
    });
    const short = doc.createElement('span');
    short.textContent = labels.responsibilityShort;
    const details = doc.createElement('details');
    const summary = style(doc.createElement('summary'), {
      cursor: 'pointer',
      color: BRAND.textSecondary,
      textDecoration: 'underline',
    });
    summary.textContent = labels.responsibilityMore;
    focusRing(summary);
    const full = style(doc.createElement('p'), { margin: '6px 0 0', color: BRAND.textSecondary });
    full.textContent = labels.responsibilityFull;
    details.append(summary, full);
    responsibility.append(short, details);

    const footer = style(doc.createElement('div'), { display: 'flex', justifyContent: 'flex-end' });
    const collapse = button(labels.collapse, 'ghost');
    collapse.addEventListener('click', () => {
      pinned = true;
      setExpanded(false);
    });
    footer.append(collapse);

    content.append(markSection, noticeSection, responsibility, footer);

    const live = style(doc.createElement('span'), VISUALLY_HIDDEN);
    live.setAttribute('aria-live', 'polite');
    live.setAttribute('data-part', 'live');

    region.append(toggle, content, live);
    root.append(region);
    parts = { region, toggle, status, badge, content, markSection, notice, dismissButton, live };

    if (win && win.addEventListener) {
      win.addEventListener('resize', place);
      listeningResize = true;
    }
    if (storage) {
      Promise.resolve()
        .then(() => storage.load())
        .then((position) => {
          if (!destroyed && validPosition(position)) {
            stored = { x: position.x, y: position.y };
            place();
          }
        })
        .catch(() => {});
    }
  }

  // ---- state ----------------------------------------------------------------------

  function announce(text) {
    if (parts && text) parts.live.textContent = text;
  }

  function render() {
    if (!parts) return;
    const elapsed = since !== null ? formatElapsed(clock() - since) : null;
    parts.status.textContent = elapsed ? labels.recordingFor(elapsed) : labels.recording;
    show(parts.badge, pending, 'inline-block');
    parts.toggle.setAttribute('aria-expanded', expanded ? 'true' : 'false');
    parts.toggle.setAttribute('title', expanded ? labels.collapse : labels.expand);
    parts.region.style.borderRadius = expanded ? '12px' : '999px';
    show(parts.content, expanded, 'flex');
    if (!reducedMotion) parts.content.style.opacity = expanded ? '1' : '0';
    show(parts.markSection, canMark, 'flex');
    parts.notice.textContent = noticeText;
    show(parts.notice, Boolean(noticeText), 'inline');
    show(parts.dismissButton, pending, 'inline-block');
  }

  function setExpanded(value) {
    expanded = Boolean(value);
    render();
    place();
  }

  function stopAttention() {
    if (attentionTimer !== null) clearTimer(attentionTimer);
    attentionTimer = null;
  }

  /** Opens the panel for a while; it collapses unless the person touched it. */
  function attention() {
    stopAttention();
    pinned = false;
    setExpanded(true);
    attentionTimer = setTimer(() => {
      attentionTimer = null;
      if (!pinned && !destroyed) setExpanded(false);
    }, ATTENTION_MS);
  }

  // ---- position -------------------------------------------------------------------

  function size() {
    const rect = host && host.getBoundingClientRect ? host.getBoundingClientRect() : null;
    return { width: (rect && rect.width) || 0, height: (rect && rect.height) || 0 };
  }

  function viewport() {
    return { width: (win && win.innerWidth) || 0, height: (win && win.innerHeight) || 0 };
  }

  function clamp(position) {
    const { width, height } = size();
    const view = viewport();
    const maxX = Math.max(MARGIN, view.width - width - MARGIN);
    const maxY = Math.max(MARGIN, view.height - height - MARGIN);
    return {
      x: Math.round(Math.min(Math.max(position.x, MARGIN), maxX)),
      y: Math.round(Math.min(Math.max(position.y, MARGIN), maxY)),
    };
  }

  function defaultPosition() {
    return { x: DEFAULT_LEFT, y: viewport().height - size().height - DEFAULT_BOTTOM };
  }

  /** Shows the panel at its stored (or default) place, always inside the window. */
  function place() {
    if (!host || destroyed) return;
    const { x, y } = clamp(stored || defaultPosition());
    host.style.left = `${x}px`;
    host.style.top = `${y}px`;
  }

  function onPointerDown(event) {
    suppressClick = false;
    if (!event || event.button !== 0) return;
    drag = {
      pointerX: event.clientX,
      pointerY: event.clientY,
      x: parseFloat(host.style.left) || 0,
      y: parseFloat(host.style.top) || 0,
      moved: false,
    };
    try {
      parts.toggle.setPointerCapture(event.pointerId);
    } catch {
      // Without capture the drag still works while the pointer stays on the pill.
    }
  }

  function onPointerMove(event) {
    if (!drag || !event) return;
    const dx = event.clientX - drag.pointerX;
    const dy = event.clientY - drag.pointerY;
    if (!drag.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
    drag.moved = true;
    const { x, y } = clamp({ x: drag.x + dx, y: drag.y + dy });
    host.style.left = `${x}px`;
    host.style.top = `${y}px`;
  }

  function onPointerUp() {
    if (!drag) return;
    const moved = drag.moved;
    drag = null;
    if (!moved) return;
    suppressClick = true;
    stored = { x: parseFloat(host.style.left) || 0, y: parseFloat(host.style.top) || 0 };
    if (storage) {
      try {
        storage.save({ ...stored });
      } catch {
        // The position is a nicety: never break the panel over it.
      }
    }
  }

  // ---- public ---------------------------------------------------------------------

  function hide() {
    stopAttention();
    expanded = false;
    pending = false;
    noticeText = '';
    drag = null;
    if (host && host.isConnected) host.remove();
  }

  const api = {
    /**
     * `{ recording, since, canMark, now }`: shown while Scrivano records this call.
     * `since`: epoch ms the recording clock started from (`null`: unknown). Starting to
     * record opens the panel with the notice pending.
     */
    update({ recording, since: start = null, canMark: marks = false, now } = {}) {
      if (destroyed) return;
      since = Number.isFinite(start) ? start : null;
      canMark = Boolean(marks);
      if (!recording) {
        shown = false;
        hide();
        return;
      }
      if (!doc.body) return;
      const starting = !shown;
      shown = true;
      if (!host) build();
      if (!host.isConnected) doc.body.append(host);
      if (starting) {
        pending = true;
        noticeText = labels.noticePending;
        render();
        place();
        attention();
      } else {
        render();
      }
      if (Number.isFinite(now)) api.tick(now);
    },
    /** Refreshes the elapsed time (called every second). */
    tick(now) {
      if (destroyed || !parts || !shown) return;
      const elapsed = since !== null ? formatElapsed((Number.isFinite(now) ? now : clock()) - since) : null;
      parts.status.textContent = elapsed ? labels.recordingFor(elapsed) : labels.recording;
    },
    /** New notice state text; `pending: false` once the participants were told. */
    setNotice(text, { pending: stillPending = true } = {}) {
      if (destroyed) return;
      noticeText = text || '';
      pending = Boolean(stillPending);
      render();
      announce(noticeText);
    },
    /** People joined after the notice: open the panel naming them. */
    remind(text) {
      if (destroyed || !shown) return;
      noticeText = text || '';
      pending = true;
      render();
      announce(noticeText);
      attention();
    },
    /** Marks now (buttons or the keyboard shortcut). `false` when not possible or not sent. */
    mark(kind) {
      if (destroyed || !shown || !canMark || !(kind === 'none' || KINDS.includes(kind))) return false;
      let sent = false;
      try {
        sent = Boolean(onMark(kind));
      } catch {
        sent = false;
      }
      announce(sent ? labels.marked(kind === 'none' ? labels.mark : labels.kinds[kind]) : labels.failed);
      return sent;
    },
    /** Removes the panel for good (the extension was reloaded or updated). */
    destroy() {
      if (destroyed) return;
      hide();
      destroyed = true;
      shown = false;
      if (listeningResize) win.removeEventListener('resize', place);
      listeningResize = false;
      host = null;
      parts = null;
    },
  };
  return api;
}
