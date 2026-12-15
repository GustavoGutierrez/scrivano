import test from 'node:test';
import assert from 'node:assert/strict';

import { isMeetCode, meetUrl, parseMeetCode } from '../src/shared/meet-code.js';

test('parses the code of a call URL', () => {
  assert.equal(parseMeetCode('https://meet.google.com/abc-defg-hij'), 'abc-defg-hij');
  assert.equal(parseMeetCode('https://meet.google.com/abc-defg-hij?authuser=1&hs=1'), 'abc-defg-hij');
  assert.equal(parseMeetCode('https://meet.google.com/abc-defg-hij/'), 'abc-defg-hij');
  assert.equal(parseMeetCode('https://meet.google.com/abc-defg-hij#x'), 'abc-defg-hij');
});

test('rejects other pages, hosts and look-alikes', () => {
  for (const url of [
    'https://meet.google.com/',
    'https://meet.google.com/landing',
    'https://meet.google.com/new',
    'https://meet.google.com/abc-defg-hijk',
    'https://meet.google.com/ABC-defg-hij',
    'https://meet.google.com/abc-defg-hij-extra',
    'http://meet.google.com/abc-defg-hij',
    'https://meet.google.com.evil.example/abc-defg-hij',
    'https://evil.example/abc-defg-hij',
    'https://meet.google.com:8443/abc-defg-hij',
    'not a url',
    '',
    null,
  ]) {
    assert.equal(parseMeetCode(url), null, String(url));
  }
});

test('codes and canonical URLs', () => {
  assert.ok(isMeetCode('abc-defg-hij'));
  assert.ok(!isMeetCode('abc-defg-hi'));
  assert.ok(!isMeetCode(42));
  assert.equal(meetUrl('abc-defg-hij'), 'https://meet.google.com/abc-defg-hij');
  assert.equal(meetUrl('nope'), null);
});
