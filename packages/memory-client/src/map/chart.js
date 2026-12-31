// Draws the map on a canvas and answers to pointer, touch, wheel, and keyboard.
//
// The same class serves the calm picture on the start page ("glance": hover and open only) and the
// full map page (pan, zoom, and drag from one memory to another to link them).

import { spaceParts } from '../lib/hues.js';
import { meets, placeName } from './names.js';
import { boundsOf } from './scene.js';

const TAU = Math.PI * 2;
const MAX_ZOOM = 3.2;
const MANY = 700; // With more points than this, they hold still between interactions.
const FACE = 'Geist, system-ui, sans-serif';

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const easeOut = (t) => 1 - (1 - t) ** 3;
const still = () => matchMedia('(prefers-reduced-motion: reduce)').matches;

// ---- colour ----

const rgb = (hex) => {
  const h = hex.replace('#', '');
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16));
};
/** `t` parts of one colour on the rest of the other. */
const mix = (a, b, t) => {
  const [x, y] = [rgb(a), rgb(b)];
  return `rgb(${x.map((v, i) => Math.round(v * t + y[i] * (1 - t))).join(' ')})`;
};
const fade = (hex, alpha) => `rgb(${rgb(hex).join(' ')} / ${alpha})`;

/** Reads the map's colours from the scoped root (or document), so host themes always apply. */
export function readTheme(root = null) {
  const el = root?.closest?.('.osm-root') ?? root ?? document.documentElement;
  const css = getComputedStyle(el);
  const get = (name, fallback = '') => css.getPropertyValue(name).trim() || fallback;
  const dark =
    el.dataset?.osmTheme === 'dark' ||
    el.dataset?.theme === 'dark' ||
    document.documentElement.dataset.theme === 'dark';
  const paper = get('--paper', dark ? '#121110' : '#fdfcf9');
  const defaultHues = dark
    ? ['#cf9005', '#4e8df0', '#29b87c', '#ea4f39', '#9278ef', '#97aa26', '#d85394', '#15b0cb', '#857d72']
    : ['#e49804', '#3073e6', '#2d7f24', '#ed6568', '#6c4fd0', '#9eb10b', '#d74588', '#00a4be', '#8d8478'];
  const hues = Array.from({ length: 9 }, (_, i) => get(`--h${i}`, defaultHues[i]));
  return {
    dark,
    paper,
    ink: get('--ink', dark ? '#f5f2ec' : '#1b1712'),
    soft: get('--soft', dark ? '#bbb4a9' : '#5a5147'),
    dim: get('--dim', dark ? '#978f84' : '#766c60'),
    sun: get('--sun', '#ffb84d'),
    warn: get('--warn', dark ? '#f0a63c' : '#d9820a'),
    hues,
    shades: hues.map((hue) => mix(hue, paper, dark ? 0.34 : 0.3)),
    // One sheet of paper per height: the higher, the fuller the colour.
    sheets: hues.map((hue) => (dark ? DARK_SHEETS : LIGHT_SHEETS).map((t) => mix(hue, paper, t))),
    edges: hues.map((hue) => (dark ? DARK_SHEETS : LIGHT_SHEETS).map((t) => mix(hue, paper, Math.min(1, t + (dark ? 0.16 : 0.2))))),
    cast: dark ? 'rgb(0 0 0 / .3)' : 'rgb(78 52 22 / .07)',
  };
}

const LIGHT_SHEETS = [0.12, 0.21, 0.31, 0.41, 0.5, 0.58, 0.65, 0.72, 0.79];
const DARK_SHEETS = [0.13, 0.19, 0.25, 0.32, 0.39, 0.46, 0.53, 0.6, 0.67];

// ---- marks ----

/** A moon whose lit part shows how strong a memory is. */
export function drawMoon(ctx, x, y, r, phase, colour, shade) {
  ctx.beginPath();
  ctx.arc(x, y, r, 0, TAU);
  ctx.fillStyle = phase > 0.97 ? colour : shade;
  ctx.fill();
  if (phase > 0.97) return;
  const edge = r * Math.cos(Math.PI * phase);
  ctx.beginPath();
  ctx.arc(x, y, r, -Math.PI / 2, Math.PI / 2);
  ctx.ellipse(x, y, Math.abs(edge), r, 0, Math.PI / 2, -Math.PI / 2, phase < 0.5);
  ctx.fillStyle = colour;
  ctx.fill();
}

/**
 * Draws the ground as stacked sheets of paper, each with a thin edge and a short shadow, and the
 * water around it as fading lines.
 *
 * @param rise 0..1, how far the sheets have been laid down.
 */
function drawLands(ctx, scene, theme, k, { strengthOf = () => 1, rise = 1 } = {}) {
  const alpha = ctx.globalAlpha;
  ctx.lineJoin = 'round';
  for (const land of scene.lands) {
    const show = strengthOf(land);
    land.ripples.forEach((path, i) => {
      ctx.globalAlpha = alpha * show * rise * (theme.dark ? 0.34 : 0.42) * (1 - i * 0.3);
      ctx.strokeStyle = theme.hues[land.hue];
      ctx.lineWidth = 0.9 / k;
      ctx.stroke(path);
    });
  }
  for (const land of scene.lands) {
    const show = 0.35 + 0.65 * strengthOf(land);
    land.layers.forEach((path, i) => {
      const laid = clamp(rise * (1 + land.layers.length * 0.35) - i * 0.35, 0, 1);
      if (!laid) return;
      ctx.save();
      ctx.globalAlpha = alpha * show * laid;
      ctx.translate(0, ((1 - laid) * 9) / k);
      ctx.fillStyle = theme.cast;
      for (const drop of [3.4, 1.9]) {
        ctx.translate(0, drop / k);
        ctx.fill(path, 'evenodd');
        ctx.translate(0, -drop / k);
      }
      ctx.fillStyle = theme.sheets[land.hue][Math.min(i, 8)];
      ctx.fill(path, 'evenodd');
      ctx.strokeStyle = theme.edges[land.hue][Math.min(i, 8)];
      ctx.lineWidth = (i ? 0.8 : 1.1) / k;
      ctx.stroke(path);
      ctx.restore();
    });
  }
  ctx.globalAlpha = alpha;
}

/** A gentle arc between two points; `bend` keeps parallel links apart. */
function arc(ctx, ax, ay, bx, by, bend) {
  const dx = bx - ax;
  const dy = by - ay;
  ctx.beginPath();
  ctx.moveTo(ax, ay);
  ctx.quadraticCurveTo((ax + bx) / 2 - dy * bend, (ay + by) / 2 + dx * bend, bx, by);
  ctx.stroke();
}

/** Draws the ground around one memory, for cards and the reader. */
export function drawPatch(canvas, scene, theme, { id, zoom = 1, shiftX = 0, shiftY = 0, names = false }) {
  const node = scene.byId.get(id);
  const box = canvas.getBoundingClientRect();
  if (!node || !box.width) return;
  const dpr = Math.min(3, devicePixelRatio || 1);
  canvas.width = Math.round(box.width * dpr);
  canvas.height = Math.round(box.height * dpr);
  const ctx = canvas.getContext('2d');
  const ox = box.width / 2 + shiftX - node.x * zoom;
  const oy = box.height / 2 + shiftY - node.y * zoom;
  ctx.setTransform(dpr * zoom, 0, 0, dpr * zoom, ox * dpr, oy * dpr);
  drawLands(ctx, scene, theme, zoom);

  const near = scene.neighbours.get(id);
  ctx.lineWidth = 1 / zoom;
  for (const { a, b, strength } of scene.near) {
    const mine = a === node || b === node;
    ctx.strokeStyle = fade(theme.ink, mine ? 0.34 : 0.06 + 0.08 * strength);
    arc(ctx, a.x, a.y, b.x, b.y, 0.12);
  }
  ctx.lineWidth = 1.4 / zoom;
  for (const { a, b } of scene.links) {
    ctx.strokeStyle = fade(theme.ink, a === node || b === node ? 0.75 : 0.3);
    arc(ctx, a.x, a.y, b.x, b.y, 0.18);
  }
  for (const other of scene.nodes) {
    if (other === node) continue;
    ctx.globalAlpha = near.has(other.id) ? 0.95 : 0.42;
    drawMoon(ctx, other.x, other.y, other.r * 0.8, other.phase, theme.hues[other.hue], theme.shades[other.hue]);
  }
  ctx.globalAlpha = 1;
  ring(ctx, node.x, node.y, node.r + 5 / zoom, theme.paper, 5 / zoom);
  drawMoon(ctx, node.x, node.y, node.r * 1.25, node.phase, theme.hues[node.hue], theme.shades[node.hue]);
  ring(ctx, node.x, node.y, node.r * 1.25 + 4 / zoom, theme.ink, 1.5 / zoom);

  if (names) {
    ctx.textRendering = 'geometricPrecision';
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const taken = [{ x: node.x * zoom + ox - 20, y: node.y * zoom + oy - 20, w: 40, h: 40 }];
    const room = { left: 0, top: 0, right: box.width, bottom: box.height };
    ctx.font = `500 12px ${FACE}`;
    for (const otherId of near) {
      const other = scene.byId.get(otherId);
      placeLabel(ctx, theme, other.label, other.x * zoom + ox, other.y * zoom + oy, other.r * zoom, taken, room, theme.soft);
    }
  }
}

function ring(ctx, x, y, r, colour, width) {
  ctx.beginPath();
  ctx.arc(x, y, r, 0, TAU);
  ctx.strokeStyle = colour;
  ctx.lineWidth = width;
  ctx.stroke();
}

/** Writes a name beside a point if `room` has space for it. `air` is what it keeps from other names. */
function placeLabel(ctx, theme, text, x, y, r, taken, room, colour, { must = false, air = 0 } = {}) {
  const w = ctx.measureText(text).width;
  const h = 16;
  const gap = r + 6;
  const spots = [
    { x: x + gap, y: y - h / 2, w, h },
    { x: x - gap - w, y: y - h / 2, w, h },
    { x: x - w / 2, y: y + gap - 1, w, h },
    { x: x - w / 2, y: y - gap - h + 1, w, h },
  ];
  const free = (s) =>
    s.x > room.left + 6 && s.y > room.top + 4 && s.x + w < room.right - 6 && s.y + h < room.bottom - 4 &&
    !taken.some((t) => meets(s, t));
  const spot = spots.find(free) ?? (must ? spots[0] : null);
  if (!spot) return false;
  taken.push({ x: spot.x - 4 - air, y: spot.y - 1 - air / 2, w: w + 8 + air * 2, h: h + 2 + air });
  halo(ctx, theme, text, spot.x, spot.y + h / 2, colour);
  return true;
}

function halo(ctx, theme, text, x, y, colour) {
  ctx.textBaseline = 'middle';
  ctx.lineJoin = 'round';
  ctx.lineWidth = 4;
  ctx.strokeStyle = fade(theme.paper, theme.dark ? 0.82 : 0.88);
  ctx.strokeText(text, x, y);
  ctx.fillStyle = colour;
  ctx.fillText(text, x, y);
}

// ---- the chart ----

export class Chart {
  /**
   * @param on `{ hover, pick, land, link }` callbacks. `hover` gets `{ id, around }` or null,
   *   `link` gets `{ from, to, x, y }` after a drag between two memories.
   */
  constructor(canvas, { glance = false, on = {} } = {}) {
    this.canvas = canvas;
    this.ctx = canvas.getContext('2d');
    this.glance = glance;
    this.on = on;
    this.scene = null;
    this.theme = readTheme(this.canvas);
    this.view = { selected: null, hits: null, space: null, insets: {}, threads: true, fresh: null };
    this.cam = null;
    this.goal = null;
    this.hovered = null;
    this.cursor = null;
    this.pointers = new Map();
    this.gesture = null;
    this.lit = new Map();
    this.born = performance.now();
    this.visible = true;
    this.lastDrawn = 0;
    this.listen();
    this.resize();
    document.fonts?.load(`500 12px Geist`).then(() => this.wake());
  }

  // -- inputs from the page --

  setScene(scene) {
    const first = !this.scene;
    const moving = new Map(this.scene?.nodes.map((n) => [n.id, [n.sx ?? n.x, n.sy ?? n.y]]) ?? []);
    for (const node of scene.nodes) [node.sx, node.sy] = moving.get(node.id) ?? [node.x, node.y];
    this.scene = scene;
    if (this.hovered && !scene.byId.has(this.hovered)) this.setHover(null);
    if (first) this.frame({ ...this.framed, jump: true });
    this.wake();
  }

  setTheme() {
    this.theme = readTheme(this.canvas);
    this.wake();
  }

  /** Updates what is emphasised. `insets` is the part of the canvas covered by other panels. */
  setView(view, { reframe = false } = {}) {
    this.view = { ...this.view, ...view };
    if (reframe) this.frame();
    this.wake();
  }

  /** Moves the camera so the given memories, Space, or everything fits the free area. */
  frame({ ids = null, space = this.view.space, jump = false, closest = 1.7 } = {}) {
    this.framed = { ids, space, closest };
    if (!this.scene || !this.width) return;
    const box = boundsOf(this.scene, { ids, space }) ?? boundsOf(this.scene);
    if (!box) return;
    const area = this.area();
    if (!ids) {
      // The names stand above the land.
      area.h -= 26;
      area.cy += 13;
    }
    const margin = ids ? 90 : 20;
    const k = clamp(
      Math.min((area.w - margin * 2) / Math.max(60, box.right - box.left), (area.h - margin * 2) / Math.max(60, box.bottom - box.top)),
      this.farthest(),
      closest,
    );
    this.goal = { x: (box.left + box.right) / 2, y: (box.top + box.bottom) / 2, k, ox: area.cx, oy: area.cy };
    if (jump || !this.cam || still()) this.cam = { ...this.goal };
    this.wake();
  }

  zoomBy(factor, x = null, y = null) {
    if (!this.goal) return;
    const g = this.goal;
    const k = clamp(g.k * factor, this.farthest(), MAX_ZOOM);
    const px = x ?? g.ox;
    const py = y ?? g.oy;
    const wx = g.x + (px - g.ox) / g.k;
    const wy = g.y + (py - g.oy) / g.k;
    this.goal = { ...g, k, x: wx - (px - g.ox) / k, y: wy - (py - g.oy) / k };
    this.wake();
  }

  destroy() {
    cancelAnimationFrame(this.raf);
    this.watcher.disconnect();
    this.sight.disconnect();
    this.stop.abort();
  }

  // -- geometry --

  /** The zoom at which everything fits with room to spare. */
  farthest() {
    const box = boundsOf(this.scene);
    const area = this.area();
    return Math.min(0.28, (0.75 * area.w) / (box.right - box.left), (0.75 * area.h) / (box.bottom - box.top));
  }

  /** The edges of the part of the canvas that no other panel covers. */
  room() {
    const { left = 0, right = 0, top = 0, bottom = 0 } = this.view.insets;
    return { left, top, right: Math.max(left + 120, this.width - right), bottom: Math.max(top + 120, this.height - bottom) };
  }

  area() {
    const { left, top, right, bottom } = this.room();
    return { w: right - left, h: bottom - top, cx: (left + right) / 2, cy: (top + bottom) / 2 };
  }

  toScreen(node) {
    const { x, y, k, ox, oy } = this.cam;
    return [(node.sx - x) * k + ox, (node.sy - y) * k + oy];
  }

  nodeAt(px, py, reach = 18) {
    if (!this.scene || !this.cam) return null;
    let best = null;
    let bestD = Infinity;
    for (const node of this.scene.nodes) {
      const [x, y] = this.toScreen(node);
      const d = Math.hypot(px - x, py - y);
      if (d < Math.max(reach, node.r * this.cam.k + 8) && d < bestD) [best, bestD] = [node, d];
    }
    return best;
  }

  landAt(px, py) {
    return this.titles?.find((t) => px > t.x - 6 && px < t.x + t.w + 6 && py > t.y - 6 && py < t.y + t.h + 6)?.space ?? null;
  }

  resize() {
    const box = this.canvas.getBoundingClientRect();
    if (!box.width || !box.height) return;
    const dpr = Math.min(2.5, devicePixelRatio || 1);
    const changed = this.width !== box.width || this.height !== box.height;
    this.width = box.width;
    this.height = box.height;
    this.dpr = dpr;
    this.canvas.width = Math.round(box.width * dpr);
    this.canvas.height = Math.round(box.height * dpr);
    if (changed && this.scene) this.frame({ ...this.framed, jump: true });
    this.draw(performance.now());
  }

  // -- interaction --

  listen() {
    this.stop = new AbortController();
    const listen = (type, fn, options = {}) => this.canvas.addEventListener(type, fn, { signal: this.stop.signal, ...options });
    const spot = (e) => {
      const box = this.canvas.getBoundingClientRect();
      return [e.clientX - box.left, e.clientY - box.top];
    };

    listen('pointerdown', (e) => {
      if (e.button) return;
      const [x, y] = spot(e);
      this.pointers.set(e.pointerId, [x, y]);
      if (this.pointers.size === 2 && !this.glance) {
        this.gesture = { kind: 'pinch', d: this.pinchSpan() };
        return;
      }
      const node = this.nodeAt(x, y, e.pointerType === 'touch' ? 26 : 18);
      this.gesture = { kind: 'press', node, x, y, startX: x, startY: y };
      if (!this.glance) this.canvas.setPointerCapture(e.pointerId);
    });

    listen('pointermove', (e) => {
      const [x, y] = spot(e);
      const g = this.gesture;
      if (this.pointers.has(e.pointerId)) this.pointers.set(e.pointerId, [x, y]);
      if (g?.kind === 'pinch' && this.pointers.size === 2) {
        const d = this.pinchSpan();
        const [a, b] = [...this.pointers.values()];
        this.zoomBy(d / g.d, (a[0] + b[0]) / 2, (a[1] + b[1]) / 2);
        this.cam = { ...this.goal };
        g.d = d;
        return;
      }
      if (g?.kind === 'press' && Math.hypot(x - g.startX, y - g.startY) > 5 && !this.glance) {
        g.kind = g.node && e.pointerType !== 'touch' && this.on.link ? 'link' : 'pan';
        this.setHover(null);
      }
      if (g?.kind === 'pan') {
        this.goal.x -= (x - g.x) / this.goal.k;
        this.goal.y -= (y - g.y) / this.goal.k;
        this.cam = { ...this.cam, x: this.goal.x, y: this.goal.y };
        [g.x, g.y] = [x, y];
        this.canvas.style.cursor = 'grabbing';
        this.wake();
        return;
      }
      if (g?.kind === 'link') {
        const target = this.nodeAt(x, y, 26);
        g.target = target && target !== g.node && target.space === g.node.space ? target : null;
        [g.x, g.y] = [x, y];
        this.canvas.style.cursor = g.target ? 'copy' : 'crosshair';
        this.wake();
        return;
      }
      if (e.pointerType === 'touch') return;
      const node = this.nodeAt(x, y);
      this.setHover(node?.id ?? null);
      this.canvas.style.cursor = node || (this.on.land && this.landAt(x, y)) ? 'pointer' : this.glance ? 'default' : 'grab';
    });

    const release = (e) => {
      const [x, y] = spot(e);
      const g = this.gesture;
      this.pointers.delete(e.pointerId);
      if (g?.kind === 'pinch') {
        if (!this.pointers.size) this.gesture = null;
        return;
      }
      this.gesture = null;
      this.canvas.style.cursor = this.glance ? 'default' : 'grab';
      if (e.type === 'pointercancel' || !g) return this.wake();
      if (g.kind === 'press') {
        const land = !g.node && this.landAt(x, y);
        if (land && this.on.land) this.on.land(land);
        else this.on.pick?.(g.node?.id ?? null, g.node?.idea ?? false);
      } else if (g.kind === 'link' && g.target) {
        this.on.link({ from: g.node.id, to: g.target.id, x, y });
      }
      this.wake();
    };
    listen('pointerup', release);
    listen('pointercancel', release);
    listen('pointerleave', () => this.gesture || this.setHover(null));

    if (!this.glance) {
      listen('wheel', (e) => {
        e.preventDefault();
        const [x, y] = spot(e);
        if (e.shiftKey) {
          this.goal.x += (e.deltaX || e.deltaY) / this.goal.k;
          return this.wake();
        }
        const step = e.deltaMode ? e.deltaY * 18 : e.deltaY;
        this.zoomBy(Math.exp(-clamp(step, -90, 90) * (e.ctrlKey ? 0.012 : 0.0032)), x, y);
        this.setHover(null);
      }, { passive: false });
      listen('dblclick', (e) => {
        const [x, y] = spot(e);
        if (!this.nodeAt(x, y)) this.zoomBy(1.7, x, y);
      });
      listen('keydown', (e) => this.key(e));
      listen('blur', () => this.steer(null));
    }

    this.watcher = new ResizeObserver(() => this.resize());
    this.watcher.observe(this.canvas);
    this.sight = new IntersectionObserver(([entry]) => {
      this.visible = entry.isIntersecting;
      if (this.visible) this.wake();
    });
    this.sight.observe(this.canvas);
    document.addEventListener('visibilitychange', () => document.hidden || this.wake(), { signal: this.stop.signal });
  }

  pinchSpan() {
    const [a, b] = [...this.pointers.values()];
    return Math.hypot(a[0] - b[0], a[1] - b[1]) || 1;
  }

  setHover(id) {
    if (this.hovered === id) return;
    this.hovered = id;
    this.on.hover?.(id ? { id, around: this.reachOf(id) } : null);
    this.wake();
  }

  /** The part of the screen taken by a memory, its neighbours, and their names. */
  reachOf(id) {
    const box = { left: Infinity, right: -Infinity, top: Infinity, bottom: -Infinity };
    for (const other of [id, ...(this.scene.neighbours.get(id) ?? [])]) {
      const node = this.scene.byId.get(other);
      const [x, y] = this.toScreen(node);
      if (x < 0 || y < 0 || x > this.width || y > this.height) continue;
      box.left = Math.min(box.left, x - 18);
      box.right = Math.max(box.right, x + 24 + node.label.length * 6.4);
      box.top = Math.min(box.top, y - 18);
      box.bottom = Math.max(box.bottom, y + 18);
    }
    const [x, y] = this.toScreen(this.scene.byId.get(id));
    return { ...box, x, y };
  }

  /** Arrow keys walk from memory to memory, so the map works without a pointer. */
  key(e) {
    const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (step && this.scene?.nodes.length) {
      e.preventDefault();
      const from = this.scene.byId.get(this.cursor);
      if (!from) return this.steer(this.nearestTo(this.cam.x, this.cam.y).id);
      let best = null;
      let bestCost = Infinity;
      for (const node of this.scene.nodes) {
        const dx = node.x - from.x;
        const dy = node.y - from.y;
        const along = dx * step[0] + dy * step[1];
        if (node === from || along <= 4) continue;
        const cost = along + Math.abs(dx * step[1] + dy * step[0]) * 2.2;
        if (cost < bestCost) [best, bestCost] = [node, cost];
      }
      if (best) this.steer(best.id);
    } else if (e.key === 'Enter' && this.cursor) this.on.pick?.(this.cursor, this.scene.byId.get(this.cursor)?.idea ?? false);
    else if (e.key === '+' || e.key === '=') this.zoomBy(1.35);
    else if (e.key === '-') this.zoomBy(1 / 1.35);
    else if (e.key === '0') this.frame({ space: null });
  }

  nearestTo(x, y) {
    return this.scene.nodes.reduce((a, b) => (Math.hypot(a.x - x, a.y - y) <= Math.hypot(b.x - x, b.y - y) ? a : b));
  }

  steer(id) {
    this.cursor = id;
    if (id) {
      const [x, y] = this.toScreen(this.scene.byId.get(id));
      const a = this.area();
      if (Math.abs(x - a.cx) > a.w * 0.4 || Math.abs(y - a.cy) > a.h * 0.38) {
        const node = this.scene.byId.get(id);
        this.goal = { ...this.goal, x: node.x, y: node.y };
      }
    }
    this.setHover(id);
    this.wake();
  }

  // -- drawing --

  wake() {
    if (this.raf || !this.visible) return;
    this.raf = requestAnimationFrame((now) => this.tick(now));
  }

  tick(now) {
    this.raf = 0;
    if (!this.visible || document.hidden || !this.scene || !this.cam) return;
    const dt = Math.min(0.05, (now - (this.then ?? now)) / 1000 || 0.016);
    this.then = now;
    const busy = this.advance(dt);
    const calm = this.calm();
    // Between interactions the points only breathe, which needs far fewer frames.
    if (busy || calm || now - this.lastDrawn > 40) this.draw(now);
    if (busy || !calm) this.wake();
    else this.then = undefined;
  }

  calm() {
    return still() || this.scene.nodes.length > MANY;
  }

  /** Moves everything a little towards where it should be. Returns whether more is to come. */
  advance(dt) {
    const ease = 1 - Math.exp(-dt * 8.5);
    let busy = Boolean(this.gesture) || performance.now() - this.born < 1600;
    const c = this.cam;
    const g = this.goal;
    if (g) {
      for (const axis of ['x', 'y', 'ox', 'oy']) {
        const gap = g[axis] - c[axis];
        if (Math.abs(gap) > 0.05) busy = true;
        c[axis] += gap * ease;
      }
      const ratio = Math.log(g.k / c.k);
      if (Math.abs(ratio) > 0.0008) busy = true;
      c.k *= Math.exp(ratio * ease);
    }
    const bright = this.bright();
    for (const node of this.scene.nodes) {
      const aim = !bright || bright.has(node.id) ? 1 : 0;
      const lit = this.lit.get(node.id) ?? 1;
      if (Math.abs(aim - lit) > 0.01) busy = true;
      this.lit.set(node.id, lit + (aim - lit) * (1 - Math.exp(-dt * 13)));
      const dx = node.x - node.sx;
      const dy = node.y - node.sy;
      if (Math.abs(dx) + Math.abs(dy) > 0.05) busy = true;
      node.sx += dx * ease;
      node.sy += dy * ease;
    }
    if (this.view.fresh?.size) busy = true;
    return busy;
  }

  /** The memories that stay bright while the rest step back, or null for all. */
  bright() {
    const { scene, view } = this;
    const around = (id) => new Set([id, ...(scene.neighbours.get(id) ?? [])]);
    if (this.gesture?.kind === 'link') return around(this.gesture.node.id);
    if (this.hovered && scene.byId.has(this.hovered)) return around(this.hovered);
    if (view.hits) return new Set(view.hits.keys());
    if (view.selected && scene.byId.has(view.selected)) return around(view.selected);
    if (view.space) return new Set(scene.nodes.filter((n) => n.space === view.space).map((n) => n.id));
    return null;
  }

  draw(now) {
    const { ctx, scene, theme, dpr, cam, view } = this;
    if (!scene || !cam || !this.width) return;
    this.lastDrawn = now;
    const { k } = cam;
    const ox = cam.ox - cam.x * k;
    const oy = cam.oy - cam.y * k;
    const age = still() ? 1 : easeOut(clamp((now - this.born) / 1500, 0, 1));
    const drift = this.calm() ? 0 : 1.5 / k;
    const litOf = (node) => this.lit.get(node.id) ?? 1;

    ctx.textRendering = 'geometricPrecision';
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, this.width, this.height);
    this.grid(ox, oy, k);

    const world = () => ctx.setTransform(dpr * k, 0, 0, dpr * k, ox * dpr, oy * dpr);
    this.ground(ox, oy, k, age);
    world();

    for (const node of scene.nodes) {
      const phase = (node.seed ??= Math.abs(Math.sin(node.x * 12.9 + node.y * 78.2)) * 100);
      node.dx = node.sx + Math.sin(now * 0.0007 + phase) * drift;
      node.dy = node.sy + Math.cos(now * 0.0006 + phase * 1.7) * drift;
    }

    const focus = this.hovered ?? view.selected;
    for (const { a, b, strength } of scene.near) {
      const mine = focus && (a.id === focus || b.id === focus);
      if (!mine && (this.glance || !view.threads)) continue;
      const shown = Math.min(litOf(a), litOf(b));
      ctx.lineWidth = (mine ? 1.3 : 1) / k;
      ctx.strokeStyle = fade(theme.ink, mine ? 0.5 : (0.05 + 0.13 * strength) * (0.2 + 0.8 * shown));
      arc(ctx, a.dx, a.dy, b.dx, b.dy, 0.12);
    }
    for (const { a, b } of scene.links) {
      const mine = focus && (a.id === focus || b.id === focus);
      const shown = Math.min(litOf(a), litOf(b));
      ctx.lineWidth = (mine ? 2 : 1.5) / k;
      ctx.strokeStyle = fade(theme.ink, (mine ? 0.85 : 0.5) * (0.16 + 0.84 * shown));
      arc(ctx, a.dx, a.dy, b.dx, b.dy, 0.18);
    }

    const g = this.gesture?.kind === 'link' ? this.gesture : null;
    if (g) {
      const end = g.target ? [g.target.dx, g.target.dy] : [(g.x - ox) / k, (g.y - oy) / k];
      ctx.lineWidth = 2 / k;
      ctx.strokeStyle = theme.ink;
      ctx.setLineDash(g.target ? [] : [5 / k, 5 / k]);
      arc(ctx, g.node.dx, g.node.dy, ...end, 0.14);
      ctx.setLineDash([]);
    }

    for (const node of scene.nodes) this.node(node, litOf(node), k, now, age, g);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.globalAlpha = clamp((age - 0.45) * 2, 0, 1);
    this.labels(ox, oy, k);
    ctx.globalAlpha = 1;
  }

  /** The land changes only with the camera, so it is kept as a picture between those moments. */
  ground(ox, oy, k, rise) {
    const { scene, theme, view, dpr } = this;
    const lone = view.hits ? null : view.space;
    const same = [scene, theme, lone, ox, oy, k, rise, this.canvas.width, this.canvas.height];
    if (!this.picture) this.picture = { canvas: document.createElement('canvas'), same: [] };
    const { canvas } = this.picture;
    if (same.some((value, i) => value !== this.picture.same[i])) {
      this.picture.same = same;
      canvas.width = this.canvas.width;
      canvas.height = this.canvas.height;
      const ctx = canvas.getContext('2d');
      ctx.setTransform(dpr * k, 0, 0, dpr * k, ox * dpr, oy * dpr);
      drawLands(ctx, scene, theme, k, { rise, strengthOf: (land) => (lone && land.space !== lone ? 0.3 : 1) });
    }
    this.ctx.drawImage(canvas, 0, 0, this.width, this.height);
  }

  /** Faint survey marks that make panning and zooming readable. */
  grid(ox, oy, k) {
    const { ctx, theme } = this;
    let gap = 130 * k;
    while (gap < 90) gap *= 2;
    ctx.strokeStyle = fade(theme.ink, theme.dark ? 0.1 : 0.085);
    ctx.lineWidth = 1;
    ctx.beginPath();
    for (let x = ((ox % gap) + gap) % gap; x < this.width; x += gap) {
      for (let y = ((oy % gap) + gap) % gap; y < this.height; y += gap) {
        const [px, py] = [Math.round(x) + 0.5, Math.round(y) + 0.5];
        ctx.moveTo(px - 3, py);
        ctx.lineTo(px + 3, py);
        ctx.moveTo(px, py - 3);
        ctx.lineTo(px, py + 3);
      }
    }
    ctx.stroke();
  }

  node(node, lit, k, now, age, link) {
    const { ctx, theme, view } = this;
    const colour = theme.hues[node.hue];
    const grow = still() ? 1 : clamp(age * 2.2 - (node.seed % 1) * 0.9, 0, 1);
    const active = node.id === this.hovered || node.id === view.selected || link?.target === node;
    // Points keep a readable size when the map is far away.
    const r = (node.r * grow * (active ? 1.22 : 1)) / Math.pow(k, 0.32);
    if (r <= 0.05) return;
    const { dx: x, dy: y } = node;
    ctx.globalAlpha = (0.2 + 0.8 * lit) * age;

    if (node.idea) {
      ring(ctx, x, y, r, fade(theme.ink, 0.55), 1.4 / k);
      ctx.globalAlpha = 1;
      return;
    }
    const rim = clamp(r * k * 0.34, 0.5, 2) / k;
    ring(ctx, x, y, r + rim / 2, theme.paper, rim);
    drawMoon(ctx, x, y, r, node.phase, colour, theme.shades[node.hue]);
    if (node.pinned) ring(ctx, x, y, r + 3.5 / k, colour, 1.3 / k);
    if (node.contested) ring(ctx, x, y, r + 4.5 / k, theme.warn, 2 / k);
    if (active) ring(ctx, x, y, r + 5 / k, theme.ink, 1.6 / k);
    if (view.fresh?.has(node.id) && !still()) {
      const wave = ((now / 1600 + node.seed) % 1);
      ctx.globalAlpha = (1 - wave) * 0.7;
      ring(ctx, x, y, r + (wave * 26) / k, colour, 1.6 / k);
    }
    ctx.globalAlpha = 1;
  }

  /** Names appear as room allows: Spaces first, then answers, then what is near the pointer. */
  labels(ox, oy, k) {
    const { ctx, scene, theme, view } = this;
    const free = this.room();
    // Names stay clear of the panels at the sides; above and below the whole canvas is theirs.
    const room = { left: free.left, right: free.right, top: 0, bottom: this.height };
    const at = (node) => [node.dx * k + ox, node.dy * k + oy];
    const shown = ctx.globalAlpha;
    const taken = [];
    const marks = []; // The points without their drift, so that no name of a Space moves with it.
    for (const node of scene.nodes) {
      if (view.hits && !view.hits.has(node.id)) continue;
      const [x, y] = at(node);
      const r = node.r * Math.pow(k, 0.68) + 1;
      taken.push({ x: x - r, y: y - r, w: r * 2, h: r * 2 });
      const above = view.hits ? 24 : 0;
      marks.push({ x: node.sx * k + ox - r, y: node.sy * k + oy - r - above, w: r * 2, h: r * 2 + above });
    }

    if (view.hits) {
      for (const [id, rank] of view.hits) {
        const node = scene.byId.get(id);
        if (!node) continue;
        const [x, y] = at(node);
        const r = node.r * Math.pow(k, 0.68);
        ctx.font = `600 11px ${FACE}`;
        const text = String(rank);
        const w = Math.max(18, ctx.measureText(text).width + 10);
        const spot = { x: x - w / 2, y: y - r - 24, w, h: 18 };
        ctx.fillStyle = theme.ink;
        ctx.beginPath();
        ctx.roundRect(spot.x, spot.y, w, 18, 9);
        ctx.fill();
        ctx.fillStyle = theme.paper;
        ctx.textBaseline = 'middle';
        ctx.textAlign = 'center';
        ctx.fillText(text, x, spot.y + 9.5);
        ctx.textAlign = 'left';
        taken.push(spot);
      }
    }

    this.titles = [];
    const least = this.width < 480 ? 15.5 : 17;
    const size = this.glance ? least : clamp(14 + 6 * k, least, 24);
    // The chosen Space comes first, so its name is never the one that finds no room.
    const lands = view.space ? [...scene.lands].sort((a, b) => (b.space === view.space) - (a.space === view.space)) : scene.lands;
    for (const land of lands) {
      const { prefix, name } = spaceParts(land.space);
      ctx.letterSpacing = '-.02em';
      ctx.font = `600 ${size}px ${FACE}`;
      const nameW = ctx.measureText(name).width;
      ctx.font = `450 ${size}px ${FACE}`;
      const prefixW = prefix ? ctx.measureText(prefix).width : 0;
      ctx.font = `500 ${size - 3.5}px ${FACE}`;
      const count = land.count.toLocaleString('en');
      const w = prefixW + nameW + 7 + ctx.measureText(count).width;
      // A name stays in sight as long as enough of its land does.
      const seen = {
        left: Math.max(free.left, land.left * k + ox),
        right: Math.min(free.right, land.right * k + ox),
        top: land.top * k + oy,
        bottom: Math.min(free.bottom, land.bottom * k + oy),
        peak: land.peak * k + ox,
        foot: land.foot * k + ox,
      };
      const high = seen.top - size - 9;
      if (seen.right - seen.left < Math.min(56, (land.right - land.left) * k) || seen.bottom - Math.max(free.top, high) < size + 14) continue;
      // Close up, points pass under the names all the time; dodging them would only be restless.
      const place = placeName({ land: seen, size: { w, h: size }, free, names: this.titles, marks: high < free.top ? [] : marks });
      if (!place) continue;
      const { x, y } = place;
      const quiet = view.space && land.space !== view.space ? 0.4 : 1;
      ctx.globalAlpha = shown * quiet;
      const mid = y + size / 2;
      if (prefix) {
        ctx.font = `450 ${size}px ${FACE}`;
        halo(ctx, theme, prefix, x, mid, theme.dim);
      }
      ctx.font = `600 ${size}px ${FACE}`;
      halo(ctx, theme, name, x + prefixW, mid, theme.ink);
      ctx.font = `500 ${size - 3.5}px ${FACE}`;
      halo(ctx, theme, count, x + prefixW + nameW + 7, mid + 0.5, theme.dim);
      ctx.globalAlpha = shown;
      const spot = { space: land.space, x: x - 4, y: y - 3, w: w + 8, h: size + 6 };
      taken.push(spot);
      this.titles.push(spot);
    }
    ctx.letterSpacing = '0px';

    const focus = this.hovered ?? this.cursor ?? view.selected;
    const named = new Set();
    const name = (node, colour, weight = 500, must = false, air = 0) => {
      if (!node || named.has(node.id)) return false;
      const [x, y] = at(node);
      if (x < -40 || y < -20 || x > this.width + 40 || y > this.height + 20) return false;
      ctx.font = `${weight} 12.5px ${FACE}`;
      const fits = placeLabel(ctx, theme, node.label, x, y, node.r * Math.pow(k, 0.68), taken, room, colour, { must, air });
      if (fits) named.add(node.id);
      return fits;
    };

    if (focus) {
      name(scene.byId.get(focus), theme.ink, 600, true);
      for (const id of scene.neighbours.get(focus) ?? []) name(scene.byId.get(id), theme.ink);
      return;
    }
    if (view.hits) {
      for (const id of view.hits.keys()) name(scene.byId.get(id), theme.ink, 550);
      return;
    }

    const inView = (node) => !view.space || node.space === view.space;
    if (k < 1.5) {
      ctx.font = `600 12.5px ${FACE}`;
      for (const shelf of scene.shelves) {
        const text = `${shelf.name}`;
        const w = ctx.measureText(text).width;
        const x = shelf.x * k + ox - w / 2;
        const y = shelf.y * k + oy - 28;
        const spot = { x: x - 5, y: y - 2, w: w + 10, h: 20 };
        if (taken.some((t) => meets(spot, t))) continue;
        halo(ctx, theme, text, x, y + 8, theme.soft);
        taken.push(spot);
      }
    }
    // At a glance each land names only what stands out; closer in, names fill the free room.
    const left = new Map(scene.lands.map((land) => [land.space, this.glance ? clamp(Math.round(land.count * 0.2), 1, 5) : Infinity]));
    const air = this.glance ? 12 : clamp(16 - 9 * k, 0, 9);
    for (const node of scene.ranked) {
      if (!inView(node) || !left.get(node.space)) continue;
      const main = node.pinned || node.degree > 2;
      if (name(node, main ? theme.ink : node.idea ? theme.dim : theme.soft, main ? 600 : 500, false, air)) left.set(node.space, left.get(node.space) - 1);
    }
  }
}
