// The Scrivano mark (assets/Scrivano.svg, simplified for 20–24 px: the white disc, the
// leaf-green "S", the microphone and the pen nib), built with createElementNS and
// setAttribute only: no image files, no HTML or SVG markup strings parsed.
// SVG_NS is the namespace identifier, not a URL that is ever requested.

export const SVG_NS = 'http://www.w3.org/2000/svg';

const DARK = '#193238';

// [tag, attributes] in drawing order; coordinates of the original 512×512 artwork.
const SHAPES = [
  ['circle', { cx: '256', cy: '256', r: '248', fill: '#ffffff' }],
  [
    'g',
    { transform: 'matrix(1.1305,0,0,1.1305,-30.65,-52.91)', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' },
    [
      // The "S": dark outline, deep green body, gradient leaf on top.
      ['path', { d: 'm 236,125 c -25,7 -55,15 -58,46 -2,25 22,51 79,64 107,24 89,113 14,122', fill: 'none', stroke: DARK, 'stroke-width': '48', 'stroke-linecap': 'butt' }],
      ['path', { d: 'm 232,119 c -88,18 -85,95 17,120 C 351,264 340,338 271,351', fill: 'none', stroke: '#126444', 'stroke-width': '36', 'stroke-linecap': 'butt' }],
      ['path', { d: 'm 233,122 c -86,17 -81,90 22,115 103,25 89,104 16,116', fill: 'none', stroke: 'url(#@leaf)', 'stroke-width': '19', 'stroke-linecap': 'butt' }],
      // Microphone.
      ['path', { d: 'm 256,159 v 25 m -19,0 h 38', fill: 'none', stroke: DARK, 'stroke-width': '19' }],
      ['path', { d: 'm 220,121 v 5 a 36,36 0 0 0 72,0 v -5', fill: 'none', stroke: DARK, 'stroke-width': '17' }],
      ['rect', { x: '230', y: '72', width: '52', height: '82', rx: '26', fill: 'url(#@lime)', stroke: DARK, 'stroke-width': '8' }],
      // Pen nib.
      ['path', { d: 'm 256,274 q -10,43 -39,70 13,26 17,46 h 44 q 4,-20 17,-46 -29,-27 -39,-70 z', fill: 'url(#@lime)', stroke: DARK, 'stroke-width': '10' }],
      ['path', { d: 'm 233,404 -8,30 q 21,15 29,42 h 4 q 8,-27 29,-42 l -8,-30 z', fill: DARK, stroke: DARK, 'stroke-width': '4' }],
    ],
  ],
];

const GRADIENTS = [
  ['leaf', { x1: '0', y1: '0', x2: '0', y2: '1' }, [['0', '#188348'], ['0.47', '#9bdf59'], ['1', '#098049']]],
  ['lime', { x1: '0', y1: '0', x2: '1', y2: '0.3' }, [['0', '#77c849'], ['1', '#aceb5b']]],
];

let counter = 0;

function element(doc, tag, attributes) {
  const node = doc.createElementNS(SVG_NS, tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  return node;
}

/**
 * The mark as an `<svg>` element of `size` px, decorative (`aria-hidden`): the text next
 * to it names Scrivano. Gradient ids are unique per call.
 */
export function createBrandMark(doc, size = 24) {
  const prefix = `scrivano-mark-${++counter}-`;
  const svg = element(doc, 'svg', {
    viewBox: '0 0 512 512',
    width: String(size),
    height: String(size),
    'aria-hidden': 'true',
    focusable: 'false',
  });
  const defs = element(doc, 'defs', {});
  for (const [name, direction, stops] of GRADIENTS) {
    const gradient = element(doc, 'linearGradient', { id: prefix + name, ...direction });
    for (const [offset, color] of stops) {
      gradient.appendChild(element(doc, 'stop', { offset, 'stop-color': color }));
    }
    defs.appendChild(gradient);
  }
  svg.appendChild(defs);
  const draw = (parent, shapes) => {
    for (const [tag, attributes, children] of shapes) {
      const resolved = {};
      for (const [name, value] of Object.entries(attributes)) {
        resolved[name] = value.replace('#@', '#' + prefix);
      }
      const node = element(doc, tag, resolved);
      if (children) draw(node, children);
      parent.appendChild(node);
    }
  };
  draw(svg, SHAPES);
  return svg;
}
