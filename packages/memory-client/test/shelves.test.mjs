import assert from 'node:assert/strict';
import { test } from 'node:test';

import { entries, readable, topicOf } from '../src/lib/digest.js';
import { HUE_COUNT, STONE, assignHues, spaceParts } from '../src/lib/hues.js';
import { ago, dayHeading, greeting, lasts, shortDate } from '../src/lib/time.js';

// Built from local parts, so these hold in every time zone.
const at = (...parts) => new Date(...parts).getTime() / 1000;
const NOW = at(2027, 2, 17, 15, 0);

// ---- times ----

test('times are said the way people say them', () => {
  assert.equal(ago(NOW - 10, NOW), 'just now');
  assert.equal(ago(NOW - 300, NOW), '5 min ago');
  assert.equal(ago(NOW - 7200, NOW), '2 h ago');
  assert.equal(ago(at(2027, 2, 16, 23, 30), NOW), 'yesterday');
  assert.equal(ago(at(2027, 2, 14, 9, 0), NOW), 'Sunday');
  assert.equal(ago(at(2027, 1, 3), NOW), '3 Feb');
  assert.equal(ago(at(2025, 1, 3), NOW), '3 Feb 2025');
  assert.equal(ago(NOW + 60, NOW), 'just now');
  assert.equal(shortDate(at(2027, 0, 1), NOW), '1 Jan');
});

test('days have headings', () => {
  assert.equal(dayHeading(NOW, NOW), 'Today');
  assert.equal(dayHeading(at(2027, 2, 16, 0, 5), NOW), 'Yesterday');
  assert.equal(dayHeading(at(2027, 2, 1), NOW), 'Monday 1 March');
  assert.equal(dayHeading(at(2026, 2, 1), NOW), '1 March 2026');
});

test('how long something lasts ends a sentence', () => {
  assert.equal(lasts(NOW + 60, NOW), 'until later today');
  assert.equal(lasts(at(2027, 2, 18, 8, 0), NOW), 'until tomorrow');
  assert.equal(lasts(at(2027, 2, 23, 8, 0), NOW), 'for 6 more days');
  assert.equal(lasts(at(2027, 5, 9), NOW), 'until about 9 Jun');
  assert.equal(lasts(at(2028, 5, 9), NOW), 'until about 9 Jun 2028');
});

test('the greeting follows the clock', () => {
  const said = (hour) => greeting(new Date(2027, 2, 17, hour));
  assert.deepEqual([4, 5, 11, 12, 17, 18, 23].map(said), [
    'Good evening', 'Good morning', 'Good morning', 'Good afternoon', 'Good afternoon', 'Good evening', 'Good evening',
  ]);
});

// ---- colours ----

test('a new Space never repaints the ones people know', () => {
  const first = assignHues(['garden', 'personal']);
  assert.equal(first.personal, 0);
  const later = assignHues(['archive', 'engineering', 'garden', 'personal'], first);
  assert.equal(later.garden, first.garden);
  assert.equal(later.personal, first.personal);
  assert.equal(new Set(Object.values(later)).size, 4);
});

test('no two Spaces share a colour, and those beyond the eighth are stone', () => {
  const slots = Object.values(assignHues(Array.from({ length: 11 }, (_, i) => `space${i}`)));
  assert.equal(new Set(slots.slice(0, HUE_COUNT)).size, HUE_COUNT);
  assert.deepEqual(slots.slice(HUE_COUNT), [STONE, STONE, STONE]);
  // Damaged storage costs nothing but the old colours.
  assert.equal(new Set(Object.values(assignHues(['a', 'b', 'c'], { a: 2, b: 2, c: 'x' }))).size, 3);
});

test('a Space name has a quiet prefix', () => {
  assert.deepEqual(spaceParts('proj:atlas'), { prefix: 'proj:', name: 'atlas' });
  assert.deepEqual(spaceParts('personal'), { prefix: '', name: 'personal' });
  assert.deepEqual(spaceParts('odd:'), { prefix: '', name: 'odd:' });
});

// ---- digests ----

test('a digest written for models becomes entries, prose stays prose', () => {
  const body = 'Arc of prices\n- #1 [ts:1767139200 | fact:work/note/prices] What it costs: 29 a month\n- #2 [ts:1767225600 | fact:work/note/trial] Two weeks free';
  assert.deepEqual(entries(body), [
    { id: 'work/note/prices', at: 1767139200, text: 'What it costs: 29 a month' },
    { id: 'work/note/trial', at: 1767225600, text: 'Two weeks free' },
  ]);
  assert.equal(entries('Prices went up twice this year.\n- once in May\n- once in June'), null);
  assert.equal(entries(''), null);
});

test('only digests that say something new are listed', () => {
  const rollup = (rollup_key, kind, title, ids, item_count = ids.length) => ({ space: 'work', rollup_key, kind, title, source_fact_ids: ids, item_count, updated_at: 1 });
  const shown = readable([
    rollup('1', 'category_inventory', 'Category Inventory: Decisions', ['a', 'b', 'c']),
    rollup('2', 'entity_timeline', 'Entity Timeline: Two', ['a', 'b']),
    rollup('3', 'entity_timeline', 'Entity Timeline: Harbour', ['b', 'a']),
    rollup('4', 'entity_timeline', 'Entity Timeline: Crew', ['a', 'b']),
    rollup('5', 'entity_timeline', 'Entity Timeline: Alone', ['a']),
    rollup('6', 'contradiction_log', 'Contradictions', ['a', 'b']),
    rollup('7', 'topic_arc', 'Chronological Topic Arc: Prices', ['a', 'b', 'c']),
  ]);
  assert.deepEqual(shown.map((d) => d.topics), [['Prices'], ['Harbour', 'Crew'], ['Decisions']]);
  assert.equal(topicOf({ title: 'Entity Timeline: Harbour' }), 'Harbour');
});
