// Where the name of a Space goes: on top of its land if there is room, beside or below it if not,
// so that no name covers another and few cover a memory.

/** The spots around a land, best first. `lean` moves the name to one side of the middle. */
const SPOTS = [
  { below: false, lean: 0, cost: 0 },
  { below: false, lean: -1, cost: 1 },
  { below: false, lean: 1, cost: 1 },
  { below: true, lean: 0, cost: 2 },
  { below: true, lean: -1, cost: 3 },
  { below: true, lean: 1, cost: 3 },
];
const COVERED = 2.5; // What covering one memory costs. More than three make no difference.

const clamp = (v, lo, hi) => Math.min(Math.max(lo, hi), Math.max(lo, v));
export const meets = (a, b) => a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;

/**
 * Finds the spot for one name. All measures are in pixels on the canvas.
 *
 * @param land   The part of the land in sight: `{ left, right, top, bottom, peak, foot }`, where
 *   `peak` and `foot` are the middles of its highest and lowest shore.
 * @param size   `{ w, h }` of the name.
 * @param free   `{ left, right, top, bottom }` that no panel covers.
 * @param names  Boxes of the names already written. None of them is ever covered.
 * @param marks  Boxes of the points, better left uncovered.
 * @returns `{ x, y }`, or null when there is no room.
 */
export function placeName({ land, size: { w, h }, free, names, marks }) {
  const spare = Math.abs(land.right - land.left - w) / 2;
  const shift = Math.max(24, Math.min(w / 2, spare));
  let best = null;
  for (const { below, lean, cost } of SPOTS) {
    // The name keeps touching its land, and never leaves the free part of the canvas.
    const middle = clamp((below ? land.foot : land.peak) + lean * shift, land.left, land.right);
    const x = clamp(middle - w / 2, free.left + 10, free.right - w - 10);
    const y = below ? Math.min(free.bottom - h - 4, land.bottom + 7) : Math.max(free.top, land.top - h - 9);
    const box = { x: x - 4, y: y - 3, w: w + 8, h: h + 6 };
    if (names.some((name) => meets(box, name))) continue;
    const covered = marks.reduce((n, mark) => n + meets(box, mark), 0);
    const total = cost + Math.min(3, covered) * COVERED;
    if (!best || total < best.total) best = { x, y, total };
  }
  return best && { x: best.x, y: best.y };
}
