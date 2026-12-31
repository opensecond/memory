// Turns memories, links, and closeness into the things the map draws: points, curves, and land.

import { contours, ringsToPath } from './contours.js';
import { layout } from './layout.js';

/** Lines in the water around a land, from the shore outwards. */
export const RIPPLES = [0.15, 0.085, 0.045];
/** Heights that get a layer of their own. One memory alone rises a little above 1. */
export const LAYERS = [0.23, 0.47, 0.74, 1.04, 1.38, 1.76, 2.2, 2.8, 3.6];

/** Labels are horizontal, so wide screens get wider land. */
const STRETCH = 1.36;

/** Linked and pinned memories stand higher; what nobody uses slowly sinks. */
const heightOf = (node) =>
  node.idea ? 0.5 : 0.62 + 0.38 * node.phase + Math.min(0.55, node.degree * 0.13) + (node.pinned ? 0.3 : 0);

/**
 * How full a memory's moon looks. Recall slips below nine in ten within days, which is normal, so
 * the moon wanes slowly and only a memory that is really fading becomes a crescent.
 */
export const moonPhase = (strength) =>
  strength === null || strength === undefined ? 1 : Math.min(1, Math.max(0.06, (strength - 0.3) / 0.62));

/**
 * @param memories Shown memories: `{ id, space, label, title, shelf, shelfKey, strength, pinned, status }`.
 * @param ideas    Concepts that links point to but no memory describes yet: `{ id, space, title }`.
 * @param links    Saved links: `{ space, from, to, kind }`.
 * @param near     Close pairs: `{ a, b, strength }`.
 * @param hues     Space to colour slot.
 * @param known    Positions inside each Space from an earlier scene.
 * @param homes    Positions of the Spaces from an earlier scene.
 */
export function buildScene({ memories, ideas, links, near, hues, known, homes, tall }) {
  const nodes = [
    ...memories.map((m) => ({
      id: m.id,
      space: m.space,
      hue: hues[m.space],
      label: m.label,
      shelfKey: m.shelfKey,
      shelf: m.shelf,
      phase: moonPhase(m.strength),
      pinned: m.pinned,
      contested: m.status === 'contested',
      idea: false,
      degree: 0,
    })),
    ...ideas.map((c) => ({
      id: c.id,
      space: c.space,
      hue: hues[c.space],
      label: c.title,
      shelfKey: null,
      shelf: null,
      phase: 1,
      pinned: false,
      contested: false,
      idea: true,
      degree: 0,
    })),
  ];
  const byId = new Map(nodes.map((node) => [node.id, node]));

  const curves = links
    .map((link) => ({ ...link, a: byId.get(link.from), b: byId.get(link.to) }))
    .filter((link) => link.a && link.b && link.a !== link.b);
  const threads = near
    .map((pair) => ({ a: byId.get(pair.a), b: byId.get(pair.b), strength: pair.strength }))
    .filter((pair) => pair.a && pair.b);
  for (const { a, b } of curves) {
    a.degree += 1;
    b.degree += 1;
  }

  const sizes = new Map();
  for (const node of nodes) if (node.shelfKey) sizes.set(node.shelfKey, (sizes.get(node.shelfKey) ?? 0) + 1);
  const placed = layout({
    nodes: nodes.map((n) => ({ id: n.id, space: n.space, group: sizes.get(n.shelfKey) > 1 ? n.shelfKey : null })),
    ties: [
      ...curves.map(({ a, b }) => ({ a: a.id, b: b.id, pull: 1 })),
      ...threads.map(({ a, b, strength }) => ({ a: a.id, b: b.id, pull: 0.15 + strength * 0.5 })),
    ],
    known,
    homes,
    tall,
  });

  const stretch = tall ? 1 : STRETCH;
  for (const node of nodes) {
    const spot = placed.at.get(node.id);
    node.x = spot.x * stretch;
    node.y = spot.y;
    node.r = node.idea ? 4 : 6 + (node.pinned ? 1.6 : 0) + Math.min(3, node.degree * 0.5);
  }

  const lands = placed.lands.map((land) => {
    const members = nodes.filter((node) => node.space === land.space);
    const rings = contours(
      members.map((node) => ({ x: node.x, y: node.y, weight: heightOf(node) })),
      [...RIPPLES, ...LAYERS],
    );
    const draw = (level) => (typeof Path2D === 'function' ? ringsToPath(level, new Path2D()) : null);
    const layers = rings.slice(RIPPLES.length).filter((level) => level.length);
    const shore = layers[0].flat();
    const xs = shore.map((p) => p[0]);
    const ys = shore.map((p) => p[1]);
    const top = Math.min(...ys);
    const bottom = Math.max(...ys);
    /** The middle of the shore along its highest or lowest part. */
    const middleOf = (points) => (Math.min(...points.map((p) => p[0])) + Math.max(...points.map((p) => p[0]))) / 2;
    return {
      space: land.space,
      hue: hues[land.space],
      count: members.filter((node) => !node.idea).length,
      ripples: rings.slice(0, RIPPLES.length).map(draw),
      layers: layers.map(draw),
      left: Math.min(...xs),
      right: Math.max(...xs),
      top,
      bottom,
      peak: middleOf(shore.filter((p) => p[1] < top + 14)),
      foot: middleOf(shore.filter((p) => p[1] > bottom - 14)),
    };
  });

  const shelves = [];
  for (const [key, count] of sizes) {
    if (count < 3) continue;
    const members = nodes.filter((node) => node.shelfKey === key);
    shelves.push({
      name: members[0].shelf,
      count,
      hue: members[0].hue,
      ids: new Set(members.map((node) => node.id)),
      x: members.reduce((sum, node) => sum + node.x, 0) / count,
      y: Math.min(...members.map((node) => node.y)),
    });
  }
  shelves.sort((a, b) => b.count - a.count);

  const neighbours = new Map(nodes.map((node) => [node.id, new Set()]));
  for (const { a, b } of [...curves, ...threads]) {
    neighbours.get(a.id).add(b.id);
    neighbours.get(b.id).add(a.id);
  }

  // What gets its name written first.
  const weigh = (node) => node.pinned * 4 + node.contested * 3 + node.degree + node.phase - Boolean(node.shelf);
  const ranked = [...nodes].sort((a, b) => weigh(b) - weigh(a));
  const homesNow = new Map(placed.lands.map((land) => [land.space, [land.x, land.y]]));
  return { nodes, byId, ranked, links: curves, near: threads, lands, shelves, neighbours, local: placed.local, homes: homesNow };
}

/** The box around some lands or points, as `{ left, right, top, bottom }`. */
export function boundsOf(scene, { space = null, ids = null } = {}) {
  if (ids) {
    const spots = ids.map((id) => scene.byId.get(id)).filter(Boolean);
    if (!spots.length) return null;
    return {
      left: Math.min(...spots.map((s) => s.x)),
      right: Math.max(...spots.map((s) => s.x)),
      top: Math.min(...spots.map((s) => s.y)),
      bottom: Math.max(...spots.map((s) => s.y)),
    };
  }
  const lands = space ? scene.lands.filter((land) => land.space === space) : scene.lands;
  if (!lands.length) return null;
  return {
    left: Math.min(...lands.map((l) => l.left)),
    right: Math.max(...lands.map((l) => l.right)),
    top: Math.min(...lands.map((l) => l.top)),
    bottom: Math.max(...lands.map((l) => l.bottom)),
  };
}
