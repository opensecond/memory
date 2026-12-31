import assert from 'node:assert/strict';
import { test } from 'node:test';

import { contours, ringsToPath } from '../src/map/contours.js';
import { chance, layout } from '../src/map/layout.js';
import { meets, placeName } from '../src/map/names.js';
import { boundsOf, buildScene, moonPhase } from '../src/map/scene.js';

/** The part of the browser's path the scene uses. */
globalThis.Path2D = class {
  steps = 0;
  moveTo() {}
  closePath() {}
  quadraticCurveTo(...at) {
    assert.ok(at.every(Number.isFinite));
    this.steps += 1;
  }
};

const nodesOf = (sizes) => Object.entries(sizes).flatMap(([space, count]) => Array.from({ length: count }, (_, i) => ({ id: `${space}/${i}`, space, group: i % 4 ? null : `${space}|file` })));
const tiesOf = (nodes) => nodes.slice(1).filter((node, i) => node.space === nodes[i].space && i % 3 === 0).map((node, i) => ({ a: node.id, b: nodes[i * 3].id, pull: 0.6 }));
const apart = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);

const nodes = nodesOf({ personal: 24, work: 40, garden: 1, 'proj:atlas': 9 });
const ties = tiesOf(nodes);

test('the same memories always make the same map', () => {
  const once = layout({ nodes, ties });
  const again = layout({ nodes: [...nodes].reverse(), ties });
  for (const node of nodes) assert.deepEqual(again.at.get(node.id), once.at.get(node.id));
  assert.equal(chance('a'), chance('a'));
  assert.notEqual(chance('a'), chance('b'));
});

test('memories keep their distance and stay on their own land', () => {
  for (const tall of [false, true]) {
    const { at, lands } = layout({ nodes, ties, tall });
    for (const [i, a] of nodes.entries()) {
      for (const b of nodes.slice(i + 1)) assert.ok(apart(at.get(a.id), at.get(b.id)) > 18, `${a.id} and ${b.id}`);
      const home = lands.find((land) => land.space === a.space);
      assert.ok(apart(at.get(a.id), home) <= home.r);
    }
    for (const [i, a] of lands.entries()) {
      for (const b of lands.slice(i + 1)) assert.ok(apart(a, b) >= a.r + b.r, `${a.space} and ${b.space}`);
    }
  }
});

test('a new memory leaves the ones people know where they are', () => {
  const before = layout({ nodes, ties });
  const homes = new Map(before.lands.map((land) => [land.space, [land.x, land.y]]));
  const more = [...nodes, { id: 'work/new', space: 'work', group: null }];
  const after = layout({ nodes: more, ties: [...ties, { a: 'work/new', b: 'work/3', pull: 1 }], known: before.local, homes });

  for (const node of nodes) {
    const [was, is] = [before, after].map((map) => map.local.get(node.id));
    assert.ok(Math.hypot(was[0] - is[0], was[1] - is[1]) < 40, node.id);
  }
  for (const land of before.lands) {
    assert.ok(apart(land, after.lands.find((l) => l.space === land.space)) < 60, land.space);
  }
  const near = apart(after.at.get('work/new'), after.at.get('work/3'));
  assert.ok(near < 140, `the newcomer sits ${Math.round(near)} from what it is linked to`);
});

test('nothing moves when nothing is new', () => {
  const before = layout({ nodes, ties });
  const homes = new Map(before.lands.map((land) => [land.space, [land.x, land.y]]));
  const after = layout({ nodes, ties, known: before.local, homes });
  assert.deepEqual([...after.local], [...before.local]);
  for (const land of before.lands) assert.ok(apart(land, after.lands.find((l) => l.space === land.space)) < 1);
});

test('a wide screen gets a wide map, a phone a tall one', () => {
  const shape = (tall) => {
    const { lands } = layout({ nodes: nodesOf({ a: 20, b: 20, c: 20, d: 20 }), ties: [], tall });
    const span = (axis) => Math.max(...lands.map((l) => l[axis] + l.r)) - Math.min(...lands.map((l) => l[axis] - l.r));
    return span('x') / span('y');
  };
  assert.ok(shape(false) > 1.1);
  assert.ok(shape(true) < 0.9);
});

test('many memories are placed quickly', () => {
  const many = nodesOf({ a: 700, b: 500, c: 300 });
  const start = performance.now();
  layout({ nodes: many, ties: tiesOf(many) });
  assert.ok(performance.now() - start < 5000);
});

test('height lines are closed rings around every memory', () => {
  const points = [{ x: 0, y: 0, weight: 1 }, { x: 90, y: 10, weight: 1 }, { x: 600, y: 0, weight: 1 }];
  const [shore, high] = contours(points, [0.2, 0.95]);
  assert.equal(shore.length, 2, 'two memories side by side share a land, a distant one has its own');
  assert.equal(high.length, 3, 'each memory has a peak');
  for (const ring of [...shore, ...high]) {
    const [first, last] = [ring[0], ring.at(-1)];
    assert.ok(Math.hypot(first[0] - last[0], first[1] - last[1]) < 15);
  }
  assert.deepEqual(contours([], [0.2, 0.9]), [[], []]);
  assert.equal(ringsToPath(shore, new Path2D()).steps, shore.reduce((sum, ring) => sum + ring.length, 0));
});

test('names of Spaces stand on their land, beside it, or below it, but never on each other', () => {
  const free = { left: 0, right: 390, top: 60, bottom: 700 };
  const size = { w: 140, h: 16 };
  const island = (x, y) => ({ left: x - 30, right: x + 30, top: y - 30, bottom: y + 30, peak: x, foot: x });
  const boxOf = ({ x, y }) => ({ x, y, w: size.w, h: size.h });
  const place = (land, names = [], marks = []) => placeName({ land, size, free, names, marks });

  const alone = place(island(200, 300));
  assert.ok(alone.x === 130 && alone.y < 270, 'centred above its land');
  assert.equal(place(island(30, 300)).x, 10, 'stays on the canvas');

  // A row of small islands, closer together than their names are wide.
  const names = [];
  for (const land of [island(80, 400), island(160, 400), island(240, 410), island(320, 390)]) {
    const spot = place(land, names);
    if (!spot) continue;
    const box = boxOf(spot);
    assert.ok(!names.some((name) => meets(box, name)));
    assert.ok(box.x < land.right && box.x + box.w > land.left, 'touches its own land');
    names.push(box);
  }
  assert.ok(names.length >= 3);

  const point = { x: 195, y: 240, w: 12, h: 30 };
  assert.ok(!meets(boxOf(place(island(200, 300), [], [point])), point), 'keeps off a memory if it can');
  assert.equal(place(island(200, 300), [{ x: 0, y: 0, w: 390, h: 700 }]), null, 'stays away when there is no room');
});

test('the moon wanes slowly and never disappears', () => {
  assert.equal(moonPhase(null), 1);
  assert.equal(moonPhase(0.95), 1);
  assert.ok(moonPhase(0.85) > 0.85);
  assert.ok(moonPhase(0.4) < 0.2);
  assert.ok(moonPhase(0) > 0);
});

const card = (id, space, more = {}) => ({ id, space, label: id, title: id, shelf: null, shelfKey: null, strength: 0.95, pinned: false, status: 'active', ...more });

test('a scene draws every link once and leaves out what it cannot place', () => {
  const scene = buildScene({
    memories: [card('a', 'work', { pinned: true }), card('b', 'work'), card('c', 'work', { status: 'contested' }), card('d', 'garden')],
    ideas: [{ id: 'waiting-list', space: 'work', title: 'Waiting list' }],
    links: [
      { space: 'work', from: 'a', to: 'b', kind: 'extends' },
      { space: 'work', from: 'a', to: 'waiting-list', kind: 'part_of' },
      { space: 'work', from: 'a', to: 'gone', kind: 'requires' },
    ],
    near: [{ a: 'b', b: 'c', strength: 0.5 }, { a: 'b', b: 'gone', strength: 0.5 }],
    hues: { work: 2, garden: 3 },
  });
  assert.equal(scene.links.length, 2);
  assert.equal(scene.near.length, 1);
  assert.deepEqual([...scene.neighbours.get('b')].sort(), ['a', 'c']);
  assert.equal(scene.ranked[0].id, 'a');
  assert.equal(scene.byId.get('c').contested, true);
  assert.deepEqual(scene.lands.map((land) => [land.space, land.count]).sort(), [['garden', 1], ['work', 3]]);

  const all = boundsOf(scene);
  const work = boundsOf(scene, { space: 'work' });
  assert.ok(all.left <= work.left && all.right >= work.right);
  assert.equal(boundsOf(scene, { space: 'nowhere' }), null);
  assert.equal(boundsOf(scene, { ids: ['gone'] }), null);
});

test('an empty memory makes an empty scene', () => {
  const scene = buildScene({ memories: [], ideas: [], links: [], near: [], hues: {} });
  assert.equal(scene.nodes.length, 0);
  assert.equal(boundsOf(scene), null);
});
