// Pictures for pages that have nothing to show yet, made of the same height lines as the map.

import { html, useMemo } from '../vendor/preact-htm.js';
import { contours, ringsToPath } from '@opensecond/memory-client/map';
import { LAYERS, RIPPLES } from '@opensecond/memory-client/map';

/** Collects curves as the `d` of an SVG path. */
class Pen {
  d = '';
  moveTo(x, y) { this.write('M', x, y); }
  quadraticCurveTo(...at) { this.write('Q', ...at); }
  closePath() { this.d += 'z'; }
  write(letter, ...at) { this.d += letter + at.map((n) => n.toFixed(1)).join(' '); }
}

const LEVELS = [...RIPPLES, ...LAYERS.slice(0, 5)];

function Land({ hue, points }) {
  const lines = useMemo(() => contours(points, LEVELS).map((rings) => ringsToPath(rings, new Pen()).d), []);
  return html`<g data-hue=${hue}>
    ${lines.map((d, i) => d && html`<path key=${i} d=${d} class=${i < RIPPLES.length ? 'ripple' : 'layer'} style=${{ '--i': i < RIPPLES.length ? i : i - RIPPLES.length }} />`)}
  </g>`;
}

/** A gentle arc from one point to another, as the map draws links. */
const Tie = ({ from, to }) => {
  const [dx, dy] = [to.x - from.x, to.y - from.y];
  return html`<path class="tie" pathLength="1" d=${`M${from.x} ${from.y}Q${(from.x + to.x) / 2 - dy * 0.16} ${(from.y + to.y) / 2 + dx * 0.16} ${to.x} ${to.y}`} />`;
};

function Point({ point: { x, y, r, hue, phase = 1, main } }) {
  const edge = Math.abs(r * Math.cos(Math.PI * phase)).toFixed(2);
  return html`<g data-hue=${hue} transform=${`translate(${x} ${y})`}>
    ${main && html`<circle r=${r + 6} class="ring" />`}
    <circle r=${r + 1.2} class="rim" /><circle r=${r} class="moon-shade" />
    <path d=${`M0 ${-r}a${r} ${r} 0 0 1 0 ${2 * r}A${edge} ${r} 0 0 ${phase < 0.5 ? 0 : 1} 0 ${-r}z`} class="lit" data-full=${phase === 1} />
    ${phase === 1 && html`<circle r=${r} class="lit" />`}
  </g>`;
}

const Picture = ({ box, children }) => html`<svg class="picture" viewBox=${box} aria-hidden="true">${children}</svg>`;

// ---- an empty shore, waiting for its first memory ----

const SHORE = [{ x: 0, y: 0, weight: 1.1 }, { x: 84, y: 26, weight: 0.55 }, { x: -92, y: 18, weight: 0.5 }];

export const Shore = () => html`<${Picture} box="-200 -100 400 232"><${Land} hue="0" points=${SHORE} /><circle r="11" class="awaited" /><//>`;

// ---- one rule that reaches every app ----

const RULE = { x: 320, y: 148, r: 11, hue: 0, weight: 1.55, main: true };
const APPS = [
  { x: 122, y: 88, r: 7.5, hue: 1, weight: 1 },
  { x: 160, y: 236, r: 7.5, hue: 3, weight: 1 },
  { x: 526, y: 78, r: 7.5, hue: 2, weight: 1 },
  { x: 492, y: 230, r: 7.5, hue: 4, weight: 1 },
];

export const OneForAll = () => html`<${Picture} box="16 -26 620 366">
  ${[RULE, ...APPS].map((p) => html`<${Land} key=${p.hue} hue=${p.hue} points=${[p]} />`)}
  ${APPS.map((app) => html`<${Tie} key=${app.hue} from=${RULE} to=${app} />`)}
  ${[...APPS, RULE].map((p) => html`<${Point} key=${p.hue} point=${p} />`)}
<//>`;

// ---- many memories that lead to one story ----

const TRAIL = [
  { x: 92, y: 176, r: 6, hue: 4, weight: 0.7, phase: 0.3 },
  { x: 186, y: 112, r: 6.5, hue: 4, weight: 0.78, phase: 0.5 },
  { x: 284, y: 170, r: 7, hue: 4, weight: 0.86, phase: 0.75 },
  { x: 384, y: 108, r: 8, hue: 4, weight: 1, phase: 1 },
  { x: 506, y: 146, r: 13, hue: 4, weight: 2, phase: 1, main: true },
];

export const OneStory = () => html`<${Picture} box="-10 -4 640 290">
  <${Land} hue="4" points=${TRAIL} />
  ${TRAIL.slice(1).map((p, i) => html`<${Tie} key=${i} from=${TRAIL[i]} to=${p} />`)}
  ${TRAIL.map((p, i) => html`<${Point} key=${i} point=${p} />`)}
<//>`;
