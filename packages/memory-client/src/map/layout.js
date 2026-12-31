// Decides where every memory lives on the map.
//
// Each Space becomes one piece of land. Inside it, linked memories pull together, memories close in
// meaning drift near each other, and memories from the same source stay neighbours. The result is
// deterministic, and known positions act as anchors, so the map someone has learned stays put when
// new memories arrive and Spaces grow.

const GAP = 46; // Closest two memories may sit.
const REACH = 210; // Beyond this distance two memories ignore each other.
const SHORE = 44; // Land around the outermost memory.
const SEA = 22; // Water between two Spaces.

/** A stable pseudo-random number in 0..1 for a string. */
export function chance(text, salt = 0) {
  let h = 2166136261 ^ salt;
  for (let i = 0; i < text.length; i += 1) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  h ^= h >>> 15;
  h = Math.imul(h, 2246822507);
  h ^= h >>> 13;
  return (h >>> 0) / 4294967296;
}

/**
 * @param nodes  `{ id, space, group }`, where `group` names a shared source or null.
 * @param ties   `{ a, b, pull }` between nodes of one Space, `pull` in 0..1.
 * @param known  Map from id to `[x, y]` relative to its Space, from an earlier layout.
 * @param homes  Map from Space to the `[x, y]` of its middle, from an earlier layout.
 * @param tall   True for portrait screens, where Spaces stack instead of spreading out.
 * @returns `{ at: Map(id -> { x, y }), local: Map(id -> [x, y]), lands: [{ space, x, y, r, count }] }`
 */
export function layout({ nodes, ties, known = new Map(), homes = new Map(), tall = false }) {
  const spaces = new Map();
  for (const node of nodes) {
    if (!spaces.has(node.space)) spaces.set(node.space, []);
    spaces.get(node.space).push(node);
  }

  const local = new Map();
  const lands = [];
  for (const [space, members] of spaces) {
    const placed = settle(space, members, ties, known);
    let r = 0;
    for (const p of placed) r = Math.max(r, Math.hypot(p.x, p.y));
    for (const p of placed) local.set(p.id, [p.x, p.y]);
    lands.push({ space, count: members.length, r: r + SHORE, x: 0, y: 0 });
  }

  place(lands, homes, tall ? TALL : WIDE);

  const at = new Map();
  const home = new Map(lands.map((land) => [land.space, land]));
  for (const node of nodes) {
    const [x, y] = local.get(node.id);
    const land = home.get(node.space);
    at.set(node.id, { x: land.x + x, y: land.y + y });
  }
  return { at, local, lands };
}

/** Places the memories of one Space around its own centre. */
function settle(space, members, ties, known) {
  const items = [...members].sort((a, b) => (a.id < b.id ? -1 : 1));
  const n = items.length;
  if (n === 1) return [{ id: items[0].id, x: 0, y: 0 }];

  const index = new Map(items.map((item, i) => [item.id, i]));
  const links = ties
    .filter((tie) => index.has(tie.a) && index.has(tie.b) && tie.a !== tie.b)
    .map((tie) => ({ a: index.get(tie.a), b: index.get(tie.b), pull: tie.pull }));
  const spread = GAP * 0.62 * Math.sqrt(n);

  const groups = [...new Set(items.map((item) => item.group).filter(Boolean))];
  const heading = new Map(groups.map((group, i) => [group, ((i + chance(space)) / groups.length) * Math.PI * 2]));

  const x = new Float64Array(n);
  const y = new Float64Array(n);
  const anchored = new Uint8Array(n);
  let anchors = 0;
  items.forEach((item, i) => {
    const old = known.get(item.id);
    if (old) {
      [x[i], y[i]] = old;
      anchored[i] = 1;
      anchors += 1;
      return;
    }
    const angle = heading.has(item.group)
      ? heading.get(item.group) + (chance(item.id, 1) - 0.5) * 1.1
      : chance(item.id, 1) * Math.PI * 2;
    const far = spread * (heading.has(item.group) ? 0.45 + chance(item.id, 2) * 0.55 : Math.sqrt(chance(item.id, 2)));
    x[i] = Math.cos(angle) * far;
    y[i] = Math.sin(angle) * far;
  });
  // A newcomer starts beside whatever it is tied to, not in a corner.
  if (anchors) {
    for (let i = 0; i < n; i += 1) {
      if (anchored[i]) continue;
      const near = links.filter((l) => (l.a === i && anchored[l.b]) || (l.b === i && anchored[l.a]));
      if (!near.length) continue;
      const others = near.map((l) => (l.a === i ? l.b : l.a));
      x[i] = others.reduce((sum, o) => sum + x[o], 0) / others.length + (chance(items[i].id, 3) - 0.5) * GAP;
      y[i] = others.reduce((sum, o) => sum + y[o], 0) / others.length + (chance(items[i].id, 4) - 0.5) * GAP;
    }
  }

  // Nothing new, nothing to move.
  const steps = anchors === n ? 0 : Math.round(Math.min(260, Math.max(70, 30_000 / n)));
  const fx = new Float64Array(n);
  const fy = new Float64Array(n);
  for (let step = 0; step < steps; step += 1) {
    const heat = 1 - step / steps;
    fx.fill(0);
    fy.fill(0);
    eachPair(x, y, REACH, (i, j) => {
      let dx = x[i] - x[j];
      let dy = y[i] - y[j];
      let d = Math.hypot(dx, dy);
      if (d > REACH) return;
      if (d < 0.01) {
        dx = chance(items[i].id, step) - 0.5;
        dy = chance(items[j].id, step) - 0.5;
        d = Math.hypot(dx, dy) || 1;
      }
      const kin = items[i].group && items[i].group === items[j].group ? 0.62 : 1;
      let push = ((GAP * GAP * 0.9) / d) * (1 - d / REACH) * kin;
      if (d < GAP) push += (GAP - d) * 1.6;
      fx[i] += (dx / d) * push;
      fy[i] += (dy / d) * push;
      fx[j] -= (dx / d) * push;
      fy[j] -= (dy / d) * push;
    });
    for (const { a, b, pull } of links) {
      const dx = x[b] - x[a];
      const dy = y[b] - y[a];
      const d = Math.hypot(dx, dy) || 1;
      const force = (d - GAP * 1.18) * (0.1 + 0.3 * pull);
      fx[a] += (dx / d) * force;
      fy[a] += (dy / d) * force;
      fx[b] -= (dx / d) * force;
      fy[b] -= (dy / d) * force;
    }
    const centres = new Map();
    items.forEach((item, i) => {
      if (!item.group) return;
      const c = centres.get(item.group) ?? { x: 0, y: 0, n: 0 };
      c.x += x[i];
      c.y += y[i];
      c.n += 1;
      centres.set(item.group, c);
    });
    for (let i = 0; i < n; i += 1) {
      const c = items[i].group && centres.get(items[i].group);
      if (c && c.n > 1) {
        fx[i] += (c.x / c.n - x[i]) * 0.07;
        fy[i] += (c.y / c.n - y[i]) * 0.07;
      }
      fx[i] -= x[i] * 0.035;
      fy[i] -= y[i] * 0.035;
      const limit = 2 + 26 * heat;
      const size = Math.hypot(fx[i], fy[i]) || 1;
      const move = (Math.min(size, limit) / size) * (0.25 + 0.75 * heat) * (anchored[i] ? 0.06 : 1);
      x[i] += fx[i] * move;
      y[i] += fy[i] * move;
    }
  }

  let cx = 0;
  let cy = 0;
  for (let i = 0; i < n; i += 1) {
    cx += x[i] / n;
    cy += y[i] / n;
  }
  // Recentre only a fresh layout: shifting a known one would move everything people remember.
  const keep = anchors > n / 2;
  return items.map((item, i) => ({ id: item.id, x: x[i] - (keep ? 0 : cx), y: y[i] - (keep ? 0 : cy) }));
}

/** Visits every pair of points that share a square of the given size or sit in touching squares. */
function eachPair(x, y, size, visit) {
  const squares = new Map();
  const key = (c, r) => c * 100_003 + r;
  for (let i = 0; i < x.length; i += 1) {
    const at = key(Math.floor(x[i] / size), Math.floor(y[i] / size));
    if (squares.has(at)) squares.get(at).push(i);
    else squares.set(at, [i]);
  }
  for (let i = 0; i < x.length; i += 1) {
    const c = Math.floor(x[i] / size);
    const r = Math.floor(y[i] / size);
    for (let dc = -1; dc <= 1; dc += 1) {
      for (let dr = -1; dr <= 1; dr += 1) {
        for (const j of squares.get(key(c + dc, r + dr)) ?? []) if (j > i) visit(i, j);
      }
    }
  }
}

/** Width of the whole map for each unit of height, before it is stretched. */
const WIDE = 1.62;
const TALL = 0.62;

/** Puts every land where it was, unless that would leave the map much smaller than it could be. */
function place(lands, homes, shape) {
  lands.sort((a, b) => b.r - a.r || (a.space < b.space ? -1 : 1));
  const fresh = pack(lands, [], shape);
  const old = lands.filter((land) => homes.has(land.space));
  let chosen = fresh;
  if (old.length > lands.length / 2) {
    const kept = old.map(({ space, r }) => ({ space, r, x: homes.get(space)[0], y: homes.get(space)[1] }));
    makeRoom(kept);
    const all = pack(lands.filter((land) => !homes.has(land.space)), kept, shape);
    if (extent(all, shape) < extent(fresh, shape) * 1.3) chosen = all;
  }
  const at = new Map(chosen.map((spot) => [spot.space, spot]));
  for (const land of lands) {
    land.x = at.get(land.space).x;
    land.y = at.get(land.space).y;
  }
}

const boxOf = (spots) => ({
  left: Math.min(...spots.map((p) => p.x - p.r)),
  right: Math.max(...spots.map((p) => p.x + p.r)),
  top: Math.min(...spots.map((p) => p.y - p.r)),
  bottom: Math.max(...spots.map((p) => p.y + p.r)),
});

/** How much of the screen's height a map needs. The camera zooms out by as much. */
function extent(spots, shape) {
  const box = boxOf(spots);
  return Math.max((box.right - box.left) / shape, box.bottom - box.top);
}

/** Pushes lands that have grown into each other apart, the smaller one further. */
function makeRoom(spots) {
  for (let round = 0; round < 120; round += 1) {
    let moved = false;
    for (let i = 0; i < spots.length; i += 1) {
      for (let j = i + 1; j < spots.length; j += 1) {
        const [a, b] = [spots[i], spots[j]];
        const dx = b.x - a.x || 0.01;
        const dy = b.y - a.y;
        const d = Math.hypot(dx, dy);
        const over = a.r + b.r + SEA - d;
        if (over < 0.5) continue;
        const share = b.r / (a.r + b.r);
        a.x -= (dx / d) * over * share;
        a.y -= (dy / d) * over * share;
        b.x += (dx / d) * over * (1 - share);
        b.y += (dy / d) * over * (1 - share);
        moved = true;
      }
    }
    if (!moved) return;
  }
}

/** Sets lands beside the ones already placed so that together they fill the screen. */
function pack(lands, before, shape) {
  const placed = [...before];
  for (const { space, r } of lands) {
    const land = { space, r, x: 0, y: 0 };
    if (placed.length) {
      const box = boxOf(placed);
      let best = null;
      for (const other of placed) {
        const d = other.r + land.r + SEA;
        for (let k = 0; k < 72; k += 1) {
          const angle = (k / 72) * Math.PI * 2 + chance(land.space) * 0.6;
          const x = other.x + Math.cos(angle) * d;
          const y = other.y + Math.sin(angle) * d;
          if (placed.some((p) => Math.hypot(p.x - x, p.y - y) < p.r + land.r + SEA - 0.5)) continue;
          const wide = Math.max(box.right, x + land.r) - Math.min(box.left, x - land.r);
          const high = Math.max(box.bottom, y + land.r) - Math.min(box.top, y - land.r);
          const cost = Math.max(wide / shape, high) + Math.hypot(x, y) * 0.12;
          if (!best || cost < best.cost) best = { x, y, cost };
        }
      }
      land.x = best.x;
      land.y = best.y;
    }
    placed.push(land);
  }
  return placed;
}
