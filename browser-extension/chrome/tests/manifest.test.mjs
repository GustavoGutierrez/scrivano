import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { EXTENSION_ID, HOST_NAME } from '../src/shared/protocol.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const REPO = join(ROOT, '..', '..');
const manifest = JSON.parse(readFileSync(join(ROOT, 'manifest.json'), 'utf8'));

function idFromKey(key) {
  const hex = createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex').slice(0, 32);
  return [...hex].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
}

test('the fixed ID comes from the public key and matches the Rust side', () => {
  assert.equal(idFromKey(manifest.key), EXTENSION_ID);
  const rust = readFileSync(join(REPO, 'crates/scrivano-bridge-protocol/src/lib.rs'), 'utf8');
  assert.match(rust, new RegExp(`EXTENSION_ID: &str = "${EXTENSION_ID}"`));
  assert.match(rust, new RegExp(`HOST_NAME: &str = "${HOST_NAME.replace(/\./g, '\\.')}"`));
});

test('the manifest key is a public key only', () => {
  assert.doesNotMatch(manifest.key, /PRIVATE/);
  // SubjectPublicKeyInfo of an RSA key starts with this DER prefix.
  assert.ok(manifest.key.startsWith('MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A'));
});

test('minimal permissions, Meet-only content script, strict CSP', () => {
  assert.equal(manifest.manifest_version, 3);
  assert.deepEqual(manifest.permissions, ['nativeMessaging', 'storage']);
  assert.equal(manifest.host_permissions, undefined);
  assert.equal(manifest.optional_permissions, undefined);
  assert.deepEqual(manifest.content_scripts.map((c) => c.matches), [['https://meet.google.com/*']]);
  for (const resource of manifest.web_accessible_resources) {
    assert.deepEqual(resource.matches, ['https://meet.google.com/*']);
  }
  const csp = manifest.content_security_policy.extension_pages;
  assert.match(csp, /script-src 'self';/);
  assert.match(csp, /object-src 'none'/);
});

test('locales have the same keys and store-sized texts', () => {
  const en = JSON.parse(readFileSync(join(ROOT, '_locales/en/messages.json'), 'utf8'));
  const es = JSON.parse(readFileSync(join(ROOT, '_locales/es/messages.json'), 'utf8'));
  assert.deepEqual(Object.keys(en).sort(), Object.keys(es).sort());
  for (const messages of [en, es]) {
    assert.ok(messages.EXT_DESCRIPTION.message.length <= 132);
    assert.ok(messages.EXT_NAME.message.length <= 75);
    for (const [key, value] of Object.entries(messages)) {
      assert.ok(value.message.trim(), key);
    }
  }
  assert.equal(manifest.default_locale, 'en');
});

test('every __MSG_ and data-i18n key exists', () => {
  const en = JSON.parse(readFileSync(join(ROOT, '_locales/en/messages.json'), 'utf8'));
  const sources = [
    readFileSync(join(ROOT, 'manifest.json'), 'utf8'),
    readFileSync(join(ROOT, 'src/popup/popup.html'), 'utf8'),
    readFileSync(join(ROOT, 'src/popup/popup.js'), 'utf8'),
    readFileSync(join(ROOT, 'src/content/main.js'), 'utf8'),
  ].join('\n');
  const keys = new Set();
  for (const m of sources.matchAll(/__MSG_([A-Z_]+)__|data-i18n="([A-Z_]+)"|'((?:HINT|VALUE|NOTICE|POPUP|MOMENT|PILL|RESPONSIBILITY)_[A-Z_]+)'/g)) {
    keys.add(m[1] || m[2] || m[3]);
  }
  for (const key of keys) assert.ok(en[key], `missing ${key}`);
});

test('no remote code or network calls in the package', () => {
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (/\.(js|html)$/.test(entry.name)) files.push(path);
    }
  };
  walk(join(ROOT, 'src'));
  for (const file of files) {
    const text = readFileSync(file, 'utf8');
    assert.doesNotMatch(text, /\bfetch\(|XMLHttpRequest|WebSocket|EventSource|https?:\/\/(?!meet\.google\.com|www\.w3\.org\/2000\/svg')/, file);
    assert.doesNotMatch(text, /\beval\(|new Function\(|innerHTML|insertAdjacentHTML/, file);
  }
});

test('the "Notify in chat" texts exist in both locales', () => {
  const keys = ['NOTICE_CHAT_BUTTON', 'NOTICE_CHAT_MESSAGE', 'NOTICE_CHAT_READY', 'NOTICE_CHAT_COPIED', 'NOTICE_CHAT_FAILED'];
  for (const locale of ['en', 'es']) {
    const messages = JSON.parse(readFileSync(join(ROOT, `_locales/${locale}/messages.json`), 'utf8'));
    for (const key of keys) assert.ok(messages[key] && messages[key].message.trim(), `${locale}: ${key}`);
  }
});

test('the late-joiner and "notice sent" texts exist with their placeholders', () => {
  const placeholders = {
    NOTICE_LATE_JOINER_ONE: ['names'],
    NOTICE_LATE_JOINERS_MANY: ['names'],
    NOTICE_NAMES_AND: ['first', 'last'],
    NOTICE_NAMES_MORE: ['names', 'count'],
  };
  for (const locale of ['en', 'es']) {
    const messages = JSON.parse(readFileSync(join(ROOT, `_locales/${locale}/messages.json`), 'utf8'));
    for (const [key, names] of Object.entries(placeholders)) {
      const entry = messages[key];
      assert.ok(entry && entry.message.trim(), `${locale}: ${key}`);
      assert.deepEqual(Object.keys(entry.placeholders || {}).sort(), [...names].sort(), `${locale}: ${key}`);
      for (const name of names) {
        assert.ok(entry.message.includes(`$${name.toUpperCase()}$`), `${locale}: ${key} uses $${name}$`);
      }
    }
  }
});

test('the Scrivano panel texts exist in both locales with their placeholders', () => {
  const placeholders = {
    PILL_REGION: [],
    PILL_RECORDING: [],
    PILL_RECORDING_FOR: ['time'],
    PILL_EXPAND: [],
    PILL_COLLAPSE: [],
    MOMENT_MARK: [],
    MOMENT_DECISION: [],
    MOMENT_TASK: [],
    MOMENT_IMPORTANT: [],
    MOMENT_FAILED: [],
    MOMENT_MARKED: ['kind'],
    MOMENT_SHORTCUT: ['keys'],
    NOTICE_PENDING: [],
    NOTICE_SENT_AT: ['time'],
    NOTICE_DISMISS: [],
    POPUP_RESPONSIBILITY_SHORT: [],
    POPUP_RESPONSIBILITY_MORE: [],
    RESPONSIBILITY_FULL: [],
  };
  for (const locale of ['en', 'es']) {
    const messages = JSON.parse(readFileSync(join(ROOT, `_locales/${locale}/messages.json`), 'utf8'));
    for (const [key, names] of Object.entries(placeholders)) {
      const entry = messages[key];
      assert.ok(entry && entry.message.trim(), `${locale}: ${key}`);
      assert.deepEqual(Object.keys(entry.placeholders || {}).sort(), [...names].sort(), `${locale}: ${key}`);
      for (const name of names) {
        assert.ok(entry.message.includes(`$${name.toUpperCase()}$`), `${locale}: ${key} uses $${name}$`);
      }
    }
    for (const gone of ['NOTICE_RECORDING', 'MOMENT_MORE', 'MOMENT_LESS']) {
      assert.equal(messages[gone], undefined, `${locale}: ${gone} is no longer used`);
    }
  }
});

test('the responsibility text is the canonical one', () => {
  const es = JSON.parse(readFileSync(join(ROOT, '_locales/es/messages.json'), 'utf8'));
  const en = JSON.parse(readFileSync(join(ROOT, '_locales/en/messages.json'), 'utf8'));
  assert.match(es.RESPONSIBILITY_FULL.message, /^Quien usa Scrivano es responsable de informar a todos los participantes/);
  assert.match(es.RESPONSIBILITY_FULL.message, /ni de sus consecuencias legales\.$/);
  assert.match(en.RESPONSIBILITY_FULL.message, /^If you use Scrivano, you are responsible for telling every participant/);
  assert.match(en.RESPONSIBILITY_FULL.message, /or for their legal consequences\.$/);
});
