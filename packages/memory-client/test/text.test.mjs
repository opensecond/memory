import assert from 'node:assert/strict';
import { test } from 'node:test';

import { entries } from '../src/lib/digest.js';
import { inline, inlineText, parse, toText } from '../src/lib/markdown.js';
import { splitText } from '../src/lib/split.js';
import { clip, describe, humanise, oneLine, origin, plainTitle, shortLabel } from '../src/lib/titles.js';
import { alike, confidence, differences, fold, indexOf, marks, passage, search, signals, terms } from '../src/lib/words.js';

// ---- Markdown ----

test('Markdown becomes blocks and never HTML', () => {
  const blocks = parse('# Prices\n\nA **bold** word and `code`.\n\n- one\n- [x] two\n  - deeper\n\n> quoted\n\n```js\nlet a = 1;\n```\n\n---');
  assert.deepEqual(blocks.map((b) => b.t), ['h', 'p', 'ul', 'quote', 'code', 'hr']);
  assert.equal(blocks[2].items[1].done, true);
  assert.equal(blocks[2].items[1].sub[0].t, 'ul');
  assert.equal(blocks[4].v, 'let a = 1;');

  // Tags stay the characters somebody typed.
  assert.deepEqual(inline('<img src=x onerror=alert(1)>'), [{ t: 'text', v: '<img src=x onerror=alert(1)>' }]);
});

test('only addresses that are safe to open become links', () => {
  const kinds = (source) => inline(source).map((span) => span.t);
  assert.deepEqual(kinds('[site](https://example.com/a_(b))'), ['a']);
  assert.deepEqual(kinds('[mail](mailto:hello@example.com)'), ['a']);
  for (const bad of ['javascript:alert(1)', 'JaVaScRiPt:alert(1)', 'data:text/html,x', 'file:///etc/hosts', '../notes.md', 'vbscript:x']) {
    assert.deepEqual(kinds(`[text](${bad})`).filter((t) => t === 'a'), [], bad);
  }
  const [link, rest] = inline('https://example.com/page.');
  assert.equal(link.href, 'https://example.com/page');
  assert.equal(rest.v, '.');
});

test('a table keeps its columns, also where a row is short', () => {
  const [table] = parse('| Plan | Price |\n|---|---|\n| Solo | 9 |\n| Team |');
  assert.equal(table.t, 'table');
  assert.deepEqual(table.rows.map((row) => row.length), [2, 2]);
  assert.equal(toText('| Plan | Price |\n|---|---|\n| Solo | 9 |'), 'Plan Price\nSolo 9');
});

test('emphasis may sit inside emphasis, and stops at code', () => {
  assert.deepEqual(inline('**all of *this***'), [
    { t: 'b', c: [{ t: 'text', v: 'all of ' }, { t: 'i', c: [{ t: 'text', v: 'this' }] }] },
  ]);
  assert.deepEqual(inline('***both***').map((span) => [span.t, span.c[0].t]), [['b', 'i']]);
  assert.deepEqual(inline('a `*` and *b*').map((span) => span.t), ['text', 'code', 'text', 'i']);
  assert.deepEqual(inline('~~old~~ new').map((span) => span.t), ['s', 'text']);
  assert.equal(inlineText('not \\*this\\*'), 'not *this*');
});

test('headings, line breaks, and pictures keep what was written', () => {
  assert.equal(toText('## Learn C#'), 'Learn C#');
  assert.equal(toText('## Closed ##'), 'Closed');
  assert.deepEqual(parse('One  \ntwo\\\nthree\nfour')[0].c.map((span) => span.t), ['text', 'br', 'text', 'br', 'text']);
  assert.equal(toText('One \ntwo'), 'One two');
  assert.deepEqual(inline('![The harbour](https://example.com/a.png)'), [{ t: 'i', c: [{ t: 'text', v: 'The harbour' }] }]);
  assert.equal(inlineText('![](https://example.com/shots/harbour.png?w=2)'), 'harbour.png');
  assert.equal(inlineText('[](https://example.com/a) and [words]()'), 'example.com/a and words');
});

test('text that was cut in the middle loses its stray marks', () => {
  assert.equal(inlineText('Signed with `a1b2c3'), 'Signed with a1b2c3');
  assert.equal(inlineText('The **price is'), 'The price is');
  assert.equal(inlineText('snake_case_name stays'), 'snake_case_name stays');
  assert.equal(inlineText('2 * 3 * 4'), '2 * 3 * 4');
});

// A memory can hold a log, a data file, or something made to hurt. The page reads every memory when
// it opens, so one that takes the square of its length to read would lock people out of all others.
test('no text can hold the page up', () => {
  const many = (text, count) => text.repeat(count);
  const ugly = {
    stars: many('*a ', 20_000),
    'under scores': many('_a ', 20_000),
    'bold in bold': many('**a *b ', 9_000),
    brackets: many('[', 60_000),
    'links in links': `${many('[', 4_000)}a${many('](https://x.y)', 4_000)}`,
    'open links': many('[a](x "', 9_000),
    'spaces in a link': `[a](${many(' ', 60_000)}x`,
    'spaces in a heading': `# a${many(' ', 60_000)}b`,
    'marks in a heading': `# a${many(' #', 30_000)} b`,
    'spaces under a table': `a | b\n${many(' ', 60_000)}x`,
    'spaces in a table rule': `a | b\n--${many(' ', 60_000)}x`,
    'dots after an address': `https://example.com/a${many('.', 60_000)}b`,
    'brackets after an address': `https://example.com/a${many(')', 60_000)}`,
    'blank lines in a list': `- a\n${many('\n', 60_000)}  b`,
    'many short lines': many('a.\n', 20_000),
    'many short items': many('- a\n\n', 12_000),
    quotes: `${many('> ', 30_000)}x`,
    ticks: many('`a ``b ', 8_000),
    data: `[${many('{"_id":"1","__v":0,"tags":["a_b","c*"],"x":[[1,2],[3,4]]},', 1_000)}]`,
    'digest lines': many('- [', 20_000),
  };
  const readers = {
    toText,
    splitText,
    entries,
    describe: (source) => describe(memory({ title: source, value: source })),
    oneLine: (source) => oneLine(source),
    passage: (source) => passage(source, 'harbour a'),
    differences: (source) => differences(source, [...source].reverse().join('')),
  };
  for (const [name, source] of Object.entries(ugly)) {
    for (const [reader, read] of Object.entries(readers)) {
      const start = performance.now();
      read(source);
      const took = Math.round(performance.now() - start);
      assert.ok(took < 2_000, `${reader} took ${took} ms for ${name}`);
    }
  }
});

// ---- several notes in one text ----

test('a pasted list becomes one part per item, under its heading', () => {
  assert.deepEqual(splitText('Office move\n\n- Keys are with Sam\n- Boxes arrive on Monday\n\n## Parking\n1. Two places behind the house'), [
    { text: 'Keys are with Sam', topic: 'Office move' },
    { text: 'Boxes arrive on Monday', topic: 'Office move' },
    { text: 'Two places behind the house', topic: 'Parking' },
  ]);
});

test('paragraphs, continued items, and code stay whole', () => {
  assert.deepEqual(splitText('First thought\ngoes on here.\n\nSecond thought.').map((p) => p.text), ['First thought\ngoes on here.', 'Second thought.']);
  assert.deepEqual(splitText('- Call the shop\n  before noon\n- Pay the bill').map((p) => p.text), ['Call the shop\nbefore noon', 'Pay the bill']);
  assert.equal(splitText('```\na\n\nb\n```').length, 1);
  assert.deepEqual(splitText(' \n\n'), []);
});

test('a sentence above a list is a note of its own, not a topic', () => {
  const parts = splitText('We moved everything on Friday.\n- The printer is upstairs');
  assert.deepEqual(parts, [
    { text: 'We moved everything on Friday.', topic: null },
    { text: 'The printer is upstairs', topic: null },
  ]);
});

// ---- names ----

const memory = (fields) => ({ title: '', value: '', subject: '', attribute: 'note_1', source: 'ui', ...fields });

test('stored names read like names', () => {
  assert.equal(humanise('release-notes_v2'), 'Release notes v2');
  assert.equal(humanise('RELEASE_NOTES'), 'Release notes');
  assert.equal(humanise('api-key-rotation'), 'API key rotation');
  assert.equal(humanise('Office move'), 'Office move');
  assert.equal(humanise('example.com'), 'example.com');
  assert.equal(humanise(null), '');
});

test('a short thought is its own headline', () => {
  const read = describe(memory({ title: 'The spare key hangs behind the do...', value: 'The spare key hangs behind the door', subject: 'The spare key hangs behind the do...' }));
  assert.equal(read.title, 'The spare key hangs behind the door');
  assert.equal(read.statement, true);
  assert.equal(read.shelf, null);
});

test('a chosen subject becomes the shelf, the first words of a note do not', () => {
  const shelf = (subject, attribute) => describe(memory({ title: 'Opening hours', value: 'Nine to five on weekdays', subject, attribute })).shelf;
  assert.equal(shelf('front-desk', 'hours'), 'Front desk');
  assert.equal(shelf('Boat checks', 'item17987000000001'), 'Boat checks');
  assert.equal(shelf('Nine to five', 'note17987000000001'), null);
  assert.equal(shelf('Nine to five', 'note_1'), null);
});

test('an imported section carries the name of its file', () => {
  const read = describe(memory({ title: 'release-notes — 2. Signing (`a1b2c3`)', value: '## 2. Signing (`a1b2c3`)\n\nKeys live in the safe.', source: 'import:docs/release-notes.md', subject: 'release-notes' }));
  assert.equal(read.shelf, 'Release notes');
  assert.equal(read.title, '2. Signing (a1b2c3)');
  assert.equal(read.body, 'Keys live in the safe.');
  assert.equal(read.label, 'Signing');
});

test('a memory without any text still has a name', () => {
  assert.equal(describe(memory({ title: null, value: null })).title, 'Untitled');
});

test('text is shortened between words', () => {
  assert.equal(clip('The small boats stay in the harbour', 20), 'The small boats…');
  assert.equal(clip('short', 20), 'short');
  assert.ok(clip('x'.repeat(80), 20).length <= 20);
  assert.equal(shortLabel('3. Signing: where the keys live'), 'Signing');
  assert.equal(plainTitle('Bring **two** ropes and a...'), 'Bring two ropes and a…');
  assert.equal(oneLine('Bring ropes\nCheck fuel.\nGo'), 'Bring ropes · Check fuel. Go');
});

test('where a memory came from is said in plain words', () => {
  const said = (source, authority) => origin({ source, authority });
  assert.equal(said('ui', 'owner'), 'You wrote this here on');
  assert.equal(said('import:notes.md', 'assistant'), 'Imported from notes.md on');
  assert.equal(said('claude-code', 'assistant'), 'Claude Code noted it on');
  assert.equal(said('cursor', 'owner'), 'You told Cursor on');
  assert.equal(said('mcp', 'assistant'), 'One of your apps noted it on');
  assert.equal(said(null, 'external'), 'One of your apps read it somewhere on');
});

// ---- finding ----

const shelf = [
  { id: 'a', title: 'Opening hours', text: 'The café opens at nine', updated_at: 3 },
  { id: 'b', title: 'Café supplies', text: 'Beans are ordered on Mondays', updated_at: 2 },
  { id: 'c', title: 'مواعيد المدرسة', text: 'تبدأ الحصة الأولى في الثامنة', updated_at: 1 },
].map((m) => ({ ...m, index: indexOf(m.title, m.text) }));
const found = (query) => search(shelf, query).map((m) => m.id);

test('search ignores case, accents, and Arabic letter variants', () => {
  assert.deepEqual(found('CAFE'), ['b', 'a']);
  assert.deepEqual(found('cafe opening'), ['a']);
  assert.deepEqual(found('مدرسه'), ['c']);
  assert.deepEqual(found('الاولى'), ['c']);
  assert.deepEqual(found('submarine'), []);
  assert.deepEqual(found('  '), []);
  assert.equal(fold('Ünïcode'), 'unicode');
});

test('small words only count when there is nothing else', () => {
  assert.deepEqual(terms('When does the café open?'), ['cafe', 'open']);
  assert.deepEqual(terms('what is it'), ['what', 'is', 'it']);
});

test('found words are marked where they stand', () => {
  assert.deepEqual(marks('The Café opens', ['cafe']), [
    { v: 'The ', hit: false },
    { v: 'Café', hit: true },
    { v: ' opens', hit: false },
  ]);
  const text = 'Beans, café, beans.';
  assert.equal(marks(text, ['beans']).map((run) => run.v).join(''), text);
});

test('the passage is the part that answers', () => {
  const source = '# Move\n\nWe start on Friday.\n\n- Keys are with Sam\n- The printer goes upstairs';
  assert.equal(passage(source, 'where does the printer go'), 'The printer goes upstairs');
  assert.equal(passage(source, 'zebra'), 'We start on Friday.');
  const long = passage(`${'word '.repeat(200)}anchor ${'word '.repeat(200)}`, 'anchor');
  assert.ok(long.includes('anchor') && long.length < 340);
});

test('a sentence answers better than a file path with the same words', () => {
  const source = 'Files: boats/colour/chart.md and boats_colour.json\n\nEvery boat gets the colour of its harbour.';
  assert.equal(passage(source, 'boat colour'), 'Every boat gets the colour of its harbour.');
  assert.equal(passage('We start on Friday.\n\nSee docs/tides/readme.md', 'tides'), 'See docs/tides/readme.md');
});

test('a line that announces a list brings the list along', () => {
  const source = 'Notes.\n\nThe crew packs three things:\n\n1. Rope.\n2. A lamp;\n3. Dry socks';
  assert.equal(passage(source, 'what does the crew pack'), 'The crew packs three things: 1) Rope 2) A lamp 3) Dry socks');
  assert.equal(passage('Before we leave:\n- check the tide\n- fill the tank', 'leave'), 'Before we leave: check the tide; fill the tank');
  assert.equal(passage('The crew says:\n\nNothing else.', 'crew'), 'The crew says:');
});

test('two versions show only what differs', () => {
  const [before, after] = differences('Bread rests one hour before baking', 'Bread rests two hours before baking');
  assert.equal(before.map((run) => run.v).join(''), 'Bread rests one hour before baking');
  assert.equal(after.map((run) => run.v).join(''), 'Bread rests two hours before baking');
  assert.equal(before.filter((run) => run.hit).map((run) => run.v).join('').trim(), 'one hour');
  assert.equal(after.filter((run) => run.hit).map((run) => run.v).join('').trim(), 'two hours');
  assert.ok(differences('Same words', 'same words').flat().every((run) => !run.hit));
});

test('likeness leaves out the words every text uses', () => {
  const words = (text) => indexOf(text).title;
  assert.equal(alike(words('the boat and the crew'), words('the train and the driver')), 0);
  assert.ok(alike(words('small boats stay in'), words('small boats go out')) > 0.3);
  assert.equal(alike([], []), 0);
});

test('a hit that shares no meaning is never called a strong answer', () => {
  const hit = { score: 0.9, lexical_score: 0.2, graph_activation: 0 };
  assert.equal(confidence({ ...hit, embedding_score: 0.6 }).level, 'strong');
  assert.equal(confidence({ ...hit, embedding_score: 0.02 }).level, 'loose');
  assert.equal(confidence({ ...hit, embedding_score: null }).level, 'strong');
  assert.deepEqual(signals({ ...hit, embedding_score: null }).map((s) => s.key), ['words', 'links']);
});
