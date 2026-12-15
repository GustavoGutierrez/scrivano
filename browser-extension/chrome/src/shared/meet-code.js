// Google Meet codes and URLs. Pure functions (unit-tested with `node --test`).

export const MEET_ORIGIN = 'https://meet.google.com';
export const MEET_URL_PREFIX = MEET_ORIGIN + '/';

const CODE_RE = /^[a-z]{3}-[a-z]{4}-[a-z]{3}$/;
const PATH_RE = /^\/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:\/|$)/;

/** `true` for a Meet code like `abc-defg-hij`. */
export function isMeetCode(code) {
  return typeof code === 'string' && CODE_RE.test(code);
}

/**
 * The Meet code of a call URL (`https://meet.google.com/abc-defg-hij?authuser=0`), or
 * `null` for any other page (landing page, other hosts, http, look-alike hosts).
 */
export function parseMeetCode(href) {
  let url;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (url.protocol !== 'https:' || url.hostname !== 'meet.google.com' || url.port !== '') {
    return null;
  }
  const match = PATH_RE.exec(url.pathname);
  return match ? match[1] : null;
}

/** Canonical call URL without query or fragment (they can carry account hints). */
export function meetUrl(code) {
  return isMeetCode(code) ? MEET_URL_PREFIX + code : null;
}
