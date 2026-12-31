// Finding, highlighting, and weighing words. Everything here is pure, and works the same for
// Latin and Arabic text.

import { blockText, parse } from './markdown.js';

const TOKEN = /[\p{L}\p{N}]+/gu;
const COMMON = new Set(
  ('a about all am an and any are as at be been but by can could did do does for from get had has have how i if in into is it its ' +
    'let me my no not of on or our should so some that the their them then there these they this to up us was we were what when where ' +
    'which who why will with would you your ' +
    'في من على الى عن ما هل كيف متى اين هذا هذه ذلك التي الذي مع او ان هو هي كان لا').split(' '),
);

/** Lowercase, without accents, and with Arabic letter variants folded together. */
export function fold(text) {
  return String(text)
    .normalize('NFKD')
    .replace(/[\u0300-\u036f\u064b-\u065f\u0670\u0640]/g, '')
    .replace(/[أإآٱ]/g, 'ا')
    .replace(/ى/g, 'ي')
    .replace(/ة/g, 'ه')
    .toLowerCase();
}

/** The words of a question that are worth looking for. */
export function terms(query) {
  const words = [...new Set(fold(query).match(TOKEN) ?? [])];
  const useful = words.filter((word) => word.length > 1 && !COMMON.has(word));
  return useful.length ? useful : words;
}

/** Whether a folded word answers a folded term: equal, or sharing a real stem. */
function matches(word, term) {
  if (word === term) return true;
  if (term.length < 3) return false;
  if (word.startsWith(term)) return true;
  if (word.startsWith('ال') && word.slice(2).startsWith(term)) return true;
  const stem = term.replace(/(ing|ies|ed|es|s)$/, '');
  return stem.length >= 4 && word.startsWith(stem);
}

/** Splits text into plain and matching runs, for highlighting. */
export function marks(text, wanted) {
  if (!wanted.length) return [{ v: text, hit: false }];
  const runs = [];
  let from = 0;
  for (const found of text.matchAll(TOKEN)) {
    const word = fold(found[0]);
    if (!wanted.some((term) => matches(word, term))) continue;
    if (found.index > from) runs.push({ v: text.slice(from, found.index), hit: false });
    runs.push({ v: found[0], hit: true });
    from = found.index + found[0].length;
  }
  if (from < text.length) runs.push({ v: text.slice(from), hit: false });
  return runs;
}

/** Instant search over memories already on screen. Every word must appear somewhere. */
export function search(memories, query) {
  const wanted = terms(query);
  if (!wanted.length) return [];
  const scored = [];
  for (const memory of memories) {
    let score = 0;
    let all = true;
    for (const term of wanted) {
      const inTitle = memory.index.title.some((word) => matches(word, term));
      const inBody = !inTitle && memory.index.body.some((word) => matches(word, term));
      if (inTitle) score += 3;
      else if (inBody) score += 1;
      else {
        all = false;
        break;
      }
    }
    if (all) scored.push({ memory, score });
  }
  return scored
    .sort((a, b) => b.score - a.score || b.memory.updated_at - a.memory.updated_at)
    .map((entry) => entry.memory);
}

/** Folded words of a memory, prepared once so typing stays instant. */
export function indexOf(title, ...rest) {
  const words = (text) => [...new Set(fold(text).match(TOKEN) ?? [])];
  return { title: words(title), body: words(rest.join(' ')) };
}

/** How much two lists of folded words share, from 0 to 1, leaving out words every text uses. */
export function alike(a, b) {
  const mine = new Set(a.filter((word) => !COMMON.has(word)));
  const theirs = new Set(b.filter((word) => !COMMON.has(word)));
  let shared = 0;
  for (const word of mine) if (theirs.has(word)) shared += 1;
  const all = mine.size + theirs.size - shared;
  return all ? shared / all : 0;
}

/** The most pairs of words compared one by one. Two versions this far apart differ as a whole. */
const MOST_PAIRS = 1_000_000;

/**
 * Compares two texts word by word.
 *
 * @returns For each text its runs `[{ v, hit }]`, where `hit` marks words the other does not have
 *   at that point.
 */
export function differences(a, b) {
  const [x, y] = [a, b].map((text) => text.match(/\s*\S+/g) ?? []);
  const [p, q] = [x, y].map((words) => words.map((word) => fold(word).replace(/[^\p{L}\p{N}]+/gu, '')));

  // Versions mostly share their beginning and end, so only the part between needs a closer look.
  let from = 0;
  while (from < p.length && from < q.length && p[from] === q[from]) from += 1;
  let same = 0;
  while (same < p.length - from && same < q.length - from && p.at(-1 - same) === q.at(-1 - same)) same += 1;
  const [m, n] = [p.length - from - same, q.length - from - same];
  const close = m * n <= MOST_PAIRS;
  const common = close ? Array.from({ length: m + 1 }, () => new Uint16Array(n + 1)) : null;
  for (let i = m - 1; close && i >= 0; i -= 1) {
    for (let j = n - 1; j >= 0; j -= 1) {
      common[i][j] = p[from + i] === q[from + j] ? common[i + 1][j + 1] + 1 : Math.max(common[i + 1][j], common[i][j + 1]);
    }
  }

  const runs = [[], []];
  const add = (side, word, hit) => {
    const last = runs[side].at(-1);
    if (last && last.hit === hit) last.v += word;
    else if (last && /^\s/.test(word) && hit) {
      last.v += word.match(/^\s+/)[0];
      runs[side].push({ v: word.trimStart(), hit });
    } else runs[side].push({ v: word, hit });
  };
  const both = (i, j) => {
    add(0, x[i], false);
    add(1, y[j], false);
  };
  for (let k = 0; k < from; k += 1) both(k, k);
  let i = 0;
  let j = 0;
  while (i < m || j < n) {
    if (close && i < m && j < n && p[from + i] === q[from + j]) both(from + i++, from + j++);
    else if (j >= n || (i < m && (!close || common[i + 1][j] >= common[i][j + 1]))) add(0, x[from + i++], true);
    else add(1, y[from + j++], true);
  }
  for (let k = 0; k < same; k += 1) both(from + m + k, from + n + k);
  return runs;
}

/** Paths, addresses, and names in code. A word inside one says little about the text around it. */
const CODED = /[\\/_]|\p{L}[.:]\p{L}/u;

/** How many of the wanted words a text uses. Those it only uses inside a path count half. */
function covers(text, wanted) {
  const [plain, coded] = [[], []];
  for (const [chunk] of text.matchAll(/\S+/g)) (CODED.test(chunk) ? coded : plain).push(chunk);
  const [said, named] = [plain, coded].map((chunks) => fold(chunks.join(' ')).match(TOKEN) ?? []);
  const uses = (words, term) => words.some((word) => matches(word, term));
  return wanted.reduce((sum, term) => sum + (uses(said, term) ? 1 : uses(named, term) ? 0.5 : 0), 0);
}

/**
 * The part of a memory that answers a question: the block that uses most of its words, or the
 * opening when the match was by meaning alone.
 */
export function passage(source, query, limit = 320) {
  const wanted = terms(query);
  const parts = [];
  const add = (block, list) => {
    const text = plainText(block);
    if (text) parts.push({ text, list });
  };
  const collect = (blocks) => {
    blocks.forEach((block, i) => {
      if (LIST.has(block.t)) {
        for (const item of block.items) {
          add({ t: 'p', c: item.c }, item.sub[0]);
          collect(item.sub);
        }
      } else if (block.t === 'quote') collect(block.c);
      else if (block.t !== 'hr' && block.t !== 'h') add(block, blocks[i + 1]);
    });
  };
  collect(parse(source));
  if (!parts.length) return '';

  let best = parts[0];
  let bestScore = 0;
  for (const part of parts) {
    const score = covers(part.text, wanted);
    if (score > bestScore) [best, bestScore] = [part, score];
  }
  // A line that announces a list says nothing without it.
  const more = best.text.endsWith(':') && LIST.has(best.list?.t) ? ` ${listed(best.list)}` : '';
  return around(best.text + more, wanted, limit);
}

const LIST = new Set(['ul', 'ol']);
const plainText = (block) => blockText(block).replace(/\s+/g, ' ').trim();

/** The first items of a list on one line. */
function listed({ t, items }) {
  const texts = items.slice(0, 8).map((item) => plainText({ t: 'p', c: item.c }).replace(/[.;,:]$/, ''));
  return t === 'ol' ? texts.map((text, i) => `${i + 1}) ${text}`).join(' ') : texts.join('; ');
}

/** Trims a long passage to a window around its first matching word. */
function around(text, wanted, limit) {
  if (text.length <= limit) return text;
  let first = 0;
  for (const found of text.matchAll(TOKEN)) {
    if (wanted.some((term) => matches(fold(found[0]), term))) {
      first = found.index;
      break;
    }
  }
  let start = Math.max(0, first - limit * 0.3);
  if (start > 0) start = text.indexOf(' ', start) + 1;
  let end = Math.min(text.length, start + limit);
  if (end < text.length) end = text.lastIndexOf(' ', end);
  return `${start > 0 ? '…' : ''}${text.slice(start, end).trim()}${end < text.length ? '…' : ''}`;
}

const clamp = (value) => Math.min(1, Math.max(0, value));

/**
 * How sure recall is about one hit. The engine's score ranks well but stays middling for a
 * question nothing answers, so a near-zero likeness in meaning pulls it down.
 */
export function confidence(hit) {
  let value = clamp(hit.score);
  if (hit.embedding_score !== null && hit.embedding_score !== undefined) {
    value = Math.min(value, clamp((hit.embedding_score - 0.05) / 0.35 + 0.15));
  }
  const level = value >= 0.7 ? 'strong' : value >= 0.42 ? 'good' : 'loose';
  return { value, level };
}

/** Why a memory came up: which signals spoke for it, each from 0 to 1. */
export function signals(hit) {
  return [
    { key: 'words', label: 'Words', value: clamp(hit.lexical_score) },
    { key: 'meaning', label: 'Meaning', value: hit.embedding_score == null ? null : clamp((hit.embedding_score - 0.05) / 0.5) },
    { key: 'links', label: 'Links', value: clamp(hit.graph_activation * 1.4) },
  ].filter((signal) => signal.value !== null);
}
