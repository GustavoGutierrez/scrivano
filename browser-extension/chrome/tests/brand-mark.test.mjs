// brand-mark.js: valid SVG nodes in the SVG namespace, no markup parsing.
import test from 'node:test';
import assert from 'node:assert/strict';

import { BRAND } from '../src/content/brand.js';
import { createBrandMark, SVG_NS } from '../src/content/brand-mark.js';

function fakeDoc() {
  const created = [];
  return {
    created,
    createElementNS(ns, tag) {
      const node = {
        ns,
        tag,
        attrs: {},
        children: [],
        setAttribute(name, value) {
          assert.equal(typeof value, 'string', `${tag}.${name} is a string`);
          node.attrs[name] = value;
        },
        appendChild(child) {
          node.children.push(child);
          return child;
        },
      };
      created.push(node);
      return node;
    },
  };
}

function walk(node, out = []) {
  out.push(node);
  for (const child of node.children) walk(child, out);
  return out;
}

test('the mark is a decorative svg built only from SVG-namespace nodes', () => {
  const doc = fakeDoc();
  const svg = createBrandMark(doc, 20);
  assert.equal(svg.tag, 'svg');
  assert.equal(svg.attrs.viewBox, '0 0 512 512');
  assert.equal(svg.attrs.width, '20');
  assert.equal(svg.attrs['aria-hidden'], 'true');
  const nodes = walk(svg);
  assert.ok(nodes.every((n) => n.ns === SVG_NS));
  const allowed = new Set(['svg', 'defs', 'linearGradient', 'stop', 'circle', 'g', 'path', 'rect']);
  assert.ok(nodes.every((n) => allowed.has(n.tag)), 'known SVG elements only');
  assert.ok(nodes.filter((n) => n.tag === 'path').every((n) => /^[mMcCqQlLhHvVaAzZ0-9 ,.\-]+$/.test(n.attrs.d)));
});

test('gradients are referenced by ids unique per mark, with the brand greens', () => {
  const first = walk(createBrandMark(fakeDoc()));
  const second = walk(createBrandMark(fakeDoc()));
  const ids = (nodes) => nodes.filter((n) => n.tag === 'linearGradient').map((n) => n.attrs.id);
  assert.equal(ids(first).length, 2);
  assert.notDeepEqual(ids(first), ids(second));
  for (const node of first) {
    for (const value of Object.values(node.attrs)) {
      const ref = /^url\(#(.+)\)$/.exec(value);
      if (ref) assert.ok(ids(first).includes(ref[1]), `${ref[1]} is defined`);
    }
  }
  const colors = first.filter((n) => n.tag === 'stop').map((n) => n.attrs['stop-color']);
  for (const green of ['#098049', '#188348', '#77c849', '#9bdf59', '#aceb5b']) {
    assert.ok(colors.includes(green), green);
  }
});

test('the brand palette is frozen and has the app colours', () => {
  assert.ok(Object.isFrozen(BRAND));
  assert.equal(BRAND.surface, '#191F23');
  assert.equal(BRAND.action, '#45E3A0');
  assert.equal(BRAND.recording, '#FF8187');
});
