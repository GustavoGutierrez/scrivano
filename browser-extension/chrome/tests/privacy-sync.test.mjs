// Keeps the privacy texts in sync with what the extension declares and uses: every
// permission, content-script origin and chrome.storage area must be named in
// docs/privacy.html, the site's extensionPrivacy page (es + en) and, for storage, the
// cookie policy in site/src/i18n/legal-{es,en}.ts. See AGENTS.md "Privacy texts stay in sync".

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const REPO = join(ROOT, '..', '..');
const manifest = JSON.parse(readFileSync(join(ROOT, 'manifest.json'), 'utf8'));
const read = (...parts) => readFileSync(join(REPO, ...parts), 'utf8');

/** The `extensionPrivacy` document of a site dictionary (es.ts / en.ts). */
function extensionPrivacy(file) {
  const source = read('site', 'src', 'i18n', file);
  const start = source.indexOf('  extensionPrivacy: {\n    meta:');
  const end = source.indexOf('contactTitle:', start);
  assert.ok(start >= 0 && end > start, `extensionPrivacy not found in ${file}`);
  return source.slice(start, end);
}

function jsFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return jsFiles(path);
    return entry.name.endsWith('.js') ? [path] : [];
  });
}

/** chrome.storage areas the code actually uses ('local', 'session', 'sync', …). */
function storageAreas() {
  const areas = new Set();
  for (const file of jsFiles(join(ROOT, 'src'))) {
    for (const match of readFileSync(file, 'utf8').matchAll(/chrome\.storage\.(\w+)/g)) {
      areas.add(match[1]);
    }
  }
  return [...areas].sort();
}

const DOCS = {
  'docs/privacy.html': read('browser-extension', 'docs', 'privacy.html'),
  'site extensionPrivacy (es)': extensionPrivacy('es.ts'),
  'site extensionPrivacy (en)': extensionPrivacy('en.ts'),
};

const declared = [
  ...(manifest.permissions ?? []),
  ...(manifest.optional_permissions ?? []),
  ...(manifest.host_permissions ?? []),
  ...(manifest.optional_host_permissions ?? []),
  ...(manifest.content_scripts ?? []).flatMap((script) => script.matches ?? []),
];

test('every permission and content-script origin is named in the privacy texts', () => {
  assert.ok(declared.length > 0);
  for (const [name, text] of Object.entries(DOCS)) {
    for (const item of declared) {
      assert.ok(text.includes(item), `${name} does not mention "${item}"`);
    }
  }
});

test('the code uses storage only through the declared storage permission', () => {
  const areas = storageAreas();
  if (areas.length > 0) assert.ok(manifest.permissions.includes('storage'));
});

test('every chrome.storage area the code uses is named in the privacy texts', () => {
  const areas = storageAreas();
  assert.ok(areas.length > 0, 'no chrome.storage use found: update this test');
  for (const [name, text] of Object.entries(DOCS)) {
    for (const area of areas) {
      assert.ok(text.includes(`chrome.storage.${area}`), `${name} does not mention chrome.storage.${area}`);
    }
  }
});

// Plain-language names of each storage area in the site's cookie policy.
const COOKIE_POLICY_WORDS = {
  en: { session: 'session storage', local: 'local storage' },
  es: { session: 'el de sesión', local: 'el local' },
};

test('the cookie policy names every storage area the extension uses', () => {
  for (const [locale, words] of Object.entries(COOKIE_POLICY_WORDS)) {
    const source = read('site', 'src', 'i18n', `legal-${locale}.ts`);
    for (const area of storageAreas()) {
      const word = words[area];
      assert.ok(word, `no ${locale} wording for chrome.storage.${area}: add it here and to the cookie policy`);
      assert.ok(source.includes(word), `legal-${locale}.ts cookie policy does not mention "${word}"`);
    }
  }
});

test('privacy.html and the site policy carry the same date', () => {
  const html = DOCS['docs/privacy.html'].match(/last updated: ([A-Z][a-z]+ \d{1,2}, \d{4})/);
  const site = DOCS['site extensionPrivacy (en)'].match(/effectiveDate: "([^"]+)"/);
  assert.ok(html && site, 'date not found');
  assert.equal(html[1], site[1]);
  const iso = DOCS['site extensionPrivacy (en)'].match(/effectiveDateIso: "([^"]+)"/);
  const isoEs = DOCS['site extensionPrivacy (es)'].match(/effectiveDateIso: "([^"]+)"/);
  assert.ok(iso && isoEs && iso[1] === isoEs[1], 'effectiveDateIso missing or different in es/en');
  assert.equal(new Date(`${site[1]} UTC`).toISOString().slice(0, 10), iso[1]);
});
