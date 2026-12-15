// Every Google Meet DOM selector lives here. Meet's markup is not a public API and
// changes without notice, so each reading tries several candidates and fails soft:
// if participants or the active speaker cannot be read, the extension still reports
// when the call starts and ends (from the URL and the in-call controls).
//
// The candidates were chosen from Meet's markup at the time of writing and MUST be
// re-checked against a live call after Meet updates (see AGENTS.md, "Meet DOM").

/** Elements that only exist while you are inside a call. */
export const IN_CALL_SELECTORS = [
  '[data-participant-id]',
  '[data-requested-participant-id]',
  'button[jsname="CQylAd"]', // leave-call button
  'button[aria-label="Leave call"]',
  'button[aria-label="Salir de la llamada"]',
];

/** Participant tiles (video grid). */
export const TILE_SELECTORS = ['[data-participant-id]', '[data-requested-participant-id]'];

/** Name element inside a tile, most specific first. Icons are skipped (see `isIcon`). */
export const TILE_NAME_SELECTORS = [
  '[data-self-name]',
  'span.notranslate:not([aria-hidden])', // live call, December 2026
  '.zWGUib',
  '[jsname="EydYod"]',
];

/** Icon fonts: their text is a ligature name such as "frame_person", never a name. */
const ICON_CLASSES = ['google-symbols', 'google-material-icons', 'material-icons', 'material-symbols'];

/** Icons of the controls only your own tile has ("Reframe", "Backgrounds and effects"). */
export const SELF_TILE_ICONS = ['frame_person', 'visual_effects'];

/** Markers of "this tile is speaking" inside a tile. */
export const SPEAKING_SELECTORS = [
  '[data-is-speaking="true"]',
  '.IisKdb:not(.gjg47c)', // animated audio ring while speaking
  '[data-audio-level]:not([data-audio-level="0"])',
];

/** Meeting title. */
export const TITLE_SELECTORS = ['[data-meeting-title]', '[data-meeting-name]'];

/** Labels Meet uses for your own tile (never reported as a participant). */
export const SELF_LABELS = ['You', 'Tú', 'Tu', 'Vos', '(You)', '(Tú)'];

function safeQuery(root, selector) {
  try {
    return root.querySelector(selector);
  } catch {
    return null;
  }
}

function safeQueryAll(root, selector) {
  try {
    return Array.from(root.querySelectorAll(selector));
  } catch {
    return [];
  }
}

function firstMatchAll(root, selectors) {
  for (const selector of selectors) {
    const found = safeQueryAll(root, selector);
    if (found.length) return found;
  }
  return [];
}

function textOf(element) {
  if (!element) return null;
  const attr = element.getAttribute && element.getAttribute('data-self-name');
  const text = (attr || element.textContent || '').replace(/\s+/g, ' ').trim();
  return text || null;
}

/** `true` while the page shows the in-call UI. */
export function isInCall(doc) {
  return IN_CALL_SELECTORS.some((selector) => safeQuery(doc, selector) !== null);
}

function isIcon(element) {
  if (element.tag === 'i' || element.tagName === 'I') return true;
  const cls = (element.getAttribute && element.getAttribute('class')) || '';
  return ICON_CLASSES.some((name) => cls.split(/\s+/).includes(name));
}

function hasSelfControls(tile) {
  return safeQueryAll(tile, 'i').some((icon) => SELF_TILE_ICONS.includes(textOf(icon)));
}

function isSelf(tile, name, selfNames) {
  if (tile.hasAttribute && tile.hasAttribute('data-self-name')) return true;
  if (safeQuery(tile, '[data-self-name]')) return true;
  if (hasSelfControls(tile)) return true;
  return SELF_LABELS.includes(name) || Boolean(selfNames && selfNames.has(name));
}

function tileName(tile) {
  for (const selector of TILE_NAME_SELECTORS) {
    for (const element of safeQueryAll(tile, selector)) {
      if (isIcon(element)) continue;
      const name = textOf(element);
      if (name) return name;
    }
  }
  return null;
}

/**
 * Adds to `selfNames` the name of any tile that shows the controls only your own tile
 * has. They render before joining (and on hover), so the name is remembered for the
 * rest of the call, when your tile looks like anyone else's. Returns `selfNames`.
 */
export function learnSelfNames(doc, selfNames) {
  for (const tile of firstMatchAll(doc, TILE_SELECTORS)) {
    if (!hasSelfControls(tile)) continue;
    const name = tileName(tile);
    if (name) selfNames.add(name);
  }
  return selfNames;
}

/**
 * Names of the other participants (your own tile is skipped), or `null` when no
 * selector matches (degraded: start/end only).
 */
export function readParticipants(doc, selfNames) {
  const tiles = firstMatchAll(doc, TILE_SELECTORS);
  if (!tiles.length) return null;
  const names = [];
  for (const tile of tiles) {
    const name = tileName(tile);
    if (name && !isSelf(tile, name, selfNames) && !names.includes(name)) names.push(name);
  }
  return names;
}

/**
 * Names of every remote participant speaking now, in page order without repeats; `[]`
 * when nobody (or only you) is speaking; `undefined` when the speaking markers cannot be
 * read (degraded).
 */
export function readActiveSpeakers(doc, selfNames) {
  const tiles = firstMatchAll(doc, TILE_SELECTORS);
  if (!tiles.length) return undefined;
  let markersSeen = false;
  const names = [];
  for (const tile of tiles) {
    if (!SPEAKING_SELECTORS.some((selector) => safeQuery(tile, selector))) continue;
    markersSeen = true;
    const name = tileName(tile);
    if (name && !isSelf(tile, name, selfNames) && !names.includes(name)) names.push(name);
  }
  if (names.length) return names;
  // Alone in the call: your own tile may have no ring at all, and nobody else speaks.
  if (tiles.every((tile) => isSelf(tile, tileName(tile), selfNames))) return [];
  // No tile shows a speaking marker: nobody speaks, or the markers changed. Meet keeps
  // the ring element on every other tile, so its total absence means the selector broke.
  const anyRing = tiles.some((tile) => safeQuery(tile, '.IisKdb, [data-audio-level], [data-is-speaking]'));
  return markersSeen || anyRing ? [] : undefined;
}

/** Meeting title, or `null` when only the code is shown. */
export function readTitle(doc, meetCode) {
  for (const selector of TITLE_SELECTORS) {
    const element = safeQuery(doc, selector);
    const value =
      element &&
      (element.getAttribute(selector.slice(1, -1)) || element.textContent || '').trim();
    if (value && value !== meetCode) return value;
  }
  const title = (doc.title || '').replace(/^\s*(Google\s+)?Meet\s*[-–—:]\s*/i, '').trim();
  if (!title || title === meetCode || /^(google\s+)?meet$/i.test(title)) return null;
  return title;
}

/** What could be read on the last check (shown in the popup). */
export function selectorHealth(doc, selfNames) {
  return {
    inCall: isInCall(doc),
    participants: readParticipants(doc, selfNames) !== null,
    speaker: readActiveSpeakers(doc, selfNames) !== undefined,
  };
}
