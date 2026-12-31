// Height lines for the map. Every memory adds a hill with a wide foot and a narrow top; the lines
// join points of equal height, so the ground rises where much is known.

const CELL = 7;
const FOOT = { size: 42, share: 0.62 }; // Joins neighbours into one land.
const TOP = { size: 19, share: 0.5 }; // Gives each memory a peak of its own.
const EDGE = FOOT.size * 3;

/**
 * @param points `{ x, y, weight }` in map units.
 * @param levels Heights to trace, lowest first. One lone memory peaks a little above its weight.
 * @returns For each level, a list of closed rings `[[x, y], ...]`.
 */
export function contours(points, levels) {
  if (!points.length) return levels.map(() => []);
  const left = Math.min(...points.map((p) => p.x)) - EDGE;
  const top = Math.min(...points.map((p) => p.y)) - EDGE;
  const cols = Math.ceil((Math.max(...points.map((p) => p.x)) + EDGE - left) / CELL) + 1;
  const rows = Math.ceil((Math.max(...points.map((p) => p.y)) + EDGE - top) / CELL) + 1;

  const height = new Float32Array(cols * rows);
  for (const { x, y, weight = 1 } of points) {
    for (const { size, share } of [FOOT, TOP]) {
      const from = { c: Math.max(0, Math.ceil((x - left - size * 3) / CELL)), r: Math.max(0, Math.ceil((y - top - size * 3) / CELL)) };
      const to = { c: Math.min(cols - 1, Math.floor((x - left + size * 3) / CELL)), r: Math.min(rows - 1, Math.floor((y - top + size * 3) / CELL)) };
      const bell = (d) => Math.exp(-(d * d) / (2 * size * size));
      const across = Array.from({ length: to.c - from.c + 1 }, (_, i) => bell(left + (from.c + i) * CELL - x));
      for (let r = from.r; r <= to.r; r += 1) {
        const down = weight * share * bell(top + r * CELL - y);
        for (let c = from.c; c <= to.c; c += 1) height[r * cols + c] += down * across[c - from.c];
      }
    }
  }
  return levels.map((level) => trace(height, cols, rows, level).map((ring) => ring.map(([c, r]) => [left + c * CELL, top + r * CELL])));
}

// Which cell edges a line crosses, by which corners stand above it (top-left is bit 8).
const CROSSINGS = {
  1: [['left', 'bottom']],
  2: [['bottom', 'right']],
  3: [['left', 'right']],
  4: [['right', 'top']],
  5: [['left', 'top'], ['right', 'bottom']],
  6: [['bottom', 'top']],
  7: [['left', 'top']],
  8: [['top', 'left']],
  9: [['top', 'bottom']],
  10: [['top', 'right'], ['bottom', 'left']],
  11: [['top', 'right']],
  12: [['right', 'left']],
  13: [['right', 'bottom']],
  14: [['bottom', 'left']],
};

/** Marching squares, joined into closed rings in grid coordinates. */
function trace(height, cols, rows, level) {
  const next = new Map();
  const at = (c, r) => height[r * cols + c];
  const cross = (a, b) => (level - a) / (b - a || 1e-6);
  for (let r = 0; r < rows - 1; r += 1) {
    for (let c = 0; c < cols - 1; c += 1) {
      const tl = at(c, r);
      const tr = at(c + 1, r);
      const br = at(c + 1, r + 1);
      const bl = at(c, r + 1);
      const mask = (tl > level ? 8 : 0) | (tr > level ? 4 : 0) | (br > level ? 2 : 0) | (bl > level ? 1 : 0);
      const lines = CROSSINGS[mask];
      if (!lines) continue;
      const edge = {
        top: { key: `h${c},${r}`, p: [c + cross(tl, tr), r] },
        bottom: { key: `h${c},${r + 1}`, p: [c + cross(bl, br), r + 1] },
        left: { key: `v${c},${r}`, p: [c, r + cross(tl, bl)] },
        right: { key: `v${c + 1},${r}`, p: [c + 1, r + cross(tr, br)] },
      };
      for (const [from, to] of lines) next.set(edge[from].key, { p: edge[from].p, to: edge[to].key });
    }
  }

  const rings = [];
  while (next.size) {
    const [start] = next.keys();
    const ring = [];
    let key = start;
    while (next.has(key)) {
      const step = next.get(key);
      next.delete(key);
      ring.push(step.p);
      key = step.to;
    }
    if (key === start && ring.length > 5) rings.push(ring);
  }
  return rings;
}

/** Draws rings as smooth closed curves into a path. */
export function ringsToPath(rings, path) {
  for (const ring of rings) {
    const n = ring.length;
    const mid = (i) => [(ring[i % n][0] + ring[(i + 1) % n][0]) / 2, (ring[i % n][1] + ring[(i + 1) % n][1]) / 2];
    path.moveTo(...mid(0));
    for (let i = 1; i <= n; i += 1) path.quadraticCurveTo(...ring[i % n], ...mid(i));
    path.closePath();
  }
  return path;
}
