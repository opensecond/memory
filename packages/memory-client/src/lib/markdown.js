// A small Markdown reader. It returns plain objects, never HTML, so whatever an agent stored can
// only ever become text, and links are limited to addresses a person can safely open.
//
// A memory can hold anything, also a long log or a broken file. Reading one takes time in
// proportion to its length: nothing here may search the rest of a text again for every character.

const SAFE_LINK = /^(https?:\/\/|mailto:)/i;
const ESCAPABLE = /[\\`*_{}[\]()#+\-.!|~<>]/;
const WORD = /[\p{L}\p{N}]/u;
const DEEPEST = 12; // Emphasis and links inside each other. Beyond this, markup stays text.
const LONGEST_LINK = 2048;

/** Reads Markdown into a list of blocks. */
export function parse(source) {
  return blocks(String(source ?? '').replace(/\r\n?/g, '\n').split('\n'), 0);
}

/** The words of a Markdown text without its markup. */
export function toText(source) {
  return flatten(parse(source)).replace(/[ \t]+/g, ' ').replace(/\n{2,}/g, '\n').trim();
}

/** The words of one line of Markdown without its markup. */
export function inlineText(source) {
  return spansText(inline(String(source ?? '').replace(/\s+/g, ' ').trim()));
}

// ---- blocks ----

const FENCE = /^\s{0,3}(`{3,}|~{3,})\s*([\w+#.-]*)/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*)$/;
const RULE = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+•]|\d{1,3}[.)])\s+(.*)$/;
const QUOTE = /^\s{0,3}>\s?(.*)$/;

function blocks(lines, depth) {
  const out = [];
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) {
      at += 1;
      continue;
    }

    const fence = FENCE.exec(line);
    if (fence) {
      const body = [];
      at += 1;
      while (at < lines.length && !lines[at].trim().startsWith(fence[1])) body.push(lines[at++]);
      at += 1;
      out.push({ t: 'code', lang: fence[2], v: body.join('\n') });
      continue;
    }

    const heading = HEADING.exec(line);
    if (heading) {
      out.push({ t: 'h', level: heading[1].length, c: inline(headingText(heading[2])) });
      at += 1;
      continue;
    }

    if (RULE.test(line)) {
      out.push({ t: 'hr' });
      at += 1;
      continue;
    }

    if (QUOTE.test(line) && depth < 6) {
      const body = [];
      while (at < lines.length && (QUOTE.test(lines[at]) || (body.length && lines[at].trim() && !startsBlock(lines[at])))) {
        const quoted = QUOTE.exec(lines[at]);
        body.push(quoted ? quoted[1] : lines[at]);
        at += 1;
      }
      out.push({ t: 'quote', c: blocks(body, depth + 1) });
      continue;
    }

    if (ITEM.test(line) && depth < 6) {
      const [list, next] = readList(lines, at, depth);
      out.push(list);
      at = next;
      continue;
    }

    if (line.includes('|') && isTableRule(lines[at + 1] ?? '')) {
      const head = cells(line);
      const rows = [];
      at += 2;
      while (at < lines.length && lines[at].includes('|') && lines[at].trim()) rows.push(cells(lines[at++]));
      out.push({ t: 'table', head, rows: rows.map((row) => head.map((_, i) => row[i] ?? [])) });
      continue;
    }

    const paragraph = [line.trimStart()];
    at += 1;
    while (at < lines.length && lines[at].trim() && !startsBlock(lines[at])) paragraph.push(lines[at++].trimStart());
    out.push({ t: 'p', c: inline(paragraph.join('\n').trimEnd()) });
  }
  return out;
}

const startsBlock = (line) =>
  FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line);

/** A heading without the `##` that may close it. A name such as "C#" keeps its own. */
export function headingText(text) {
  const line = text.trim();
  let end = line.length;
  while (line[end - 1] === '#') end -= 1;
  return end < line.length && /^\s?$/.test(line[end - 1] ?? '') ? line.slice(0, end).trimEnd() : line;
}

const isTableRule = (line) =>
  line.trim().replace(/^\||\|$/g, '').split('|').every((cell) => /^:?-{2,}:?$/.test(cell.trim()));

function readList(lines, start, depth) {
  const first = ITEM.exec(lines[start]);
  const indent = first[1].length;
  const ordered = /\d/.test(first[2]);
  const list = { t: ordered ? 'ol' : 'ul', start: ordered ? parseInt(first[2], 10) : 1, items: [] };
  let at = start;
  while (at < lines.length) {
    const item = ITEM.exec(lines[at]);
    if (!item || item[1].length > indent + 1 || item[1].length < indent - 1 || /\d/.test(item[2]) !== ordered) break;
    const text = [item[3]];
    const inner = [];
    at += 1;
    while (at < lines.length) {
      const line = lines[at];
      if (!line.trim()) {
        let next = at;
        while (next < lines.length && !lines[next].trim()) next += 1;
        const continues = next < lines.length && lines[next].search(/\S/) > indent + 1;
        if (!continues) break;
        for (; at < next; at += 1) inner.push('');
        continue;
      }
      const deeper = line.search(/\S/) > indent + 1;
      if (deeper && (inner.length || startsBlock(line))) inner.push(line);
      else if (startsBlock(line)) break;
      else if (inner.length) inner.push(line);
      else text.push(line.trimStart());
      at += 1;
    }
    const task = /^\[([ xX])\]\s+/.exec(text[0]);
    if (task) text[0] = text[0].slice(task[0].length);
    list.items.push({
      c: inline(text.join('\n').trimEnd()),
      done: task ? task[1] !== ' ' : null,
      sub: inner.length ? blocks(dedent(inner), depth + 1) : [],
    });
    while (at < lines.length && !lines[at].trim() && ITEM.test(lines[at + 1] ?? '')) at += 1;
  }
  return [list, at];
}

function dedent(lines) {
  const shallowest = lines.reduce((least, l) => (l.trim() ? Math.min(least, l.search(/\S/)) : least), Infinity);
  return lines.map((l) => l.slice(Math.min(shallowest, l.search(/\S|$/))));
}

const cells = (line) =>
  line
    .trim()
    .replace(/^\||\|$/g, '')
    .split(/(?<!\\)\|/)
    .map((cell) => inline(cell.replace(/\\\|/g, '|').trim()));

// ---- spans ----

/** A run of characters that mean nothing but themselves. */
const PLAIN = /[^\\\n`[!<hH*_~]+/y;
const BARE_LINK = /https?:\/\/[^\s<>"'`]+/iy;
const ANGLE_LINK = /<((?:https?:\/\/|mailto:)[^>\s]{1,2048})>/iy;
const WIKI = /\[\[([^\]|\n]{1,120})(?:\|([^\]\n]{1,120}))?\]\]/y;
const MARKER = /\*\*\*|\*\*|__|~~|\*|_/y;
const TARGET = /^\(\s*<?([^\s()<>]+(?:\([^\s()]*\)[^\s()<>]*)*)>?(?:\s+["'(][^\n]*?["')])?\s*\)/;

const readAt = (pattern, source, at) => {
  pattern.lastIndex = at;
  return pattern.exec(source);
};

/** Reads the inline markup of one block. */
export function inline(source, depth = 0) {
  if (depth > DEEPEST) return [{ t: 'text', v: source }];
  const out = [];
  let text = '';
  let at = 0;
  let brackets = null;
  let ends = null;
  const flush = () => {
    if (text) out.push({ t: 'text', v: text });
    text = '';
  };
  const add = (span, length) => {
    flush();
    out.push(span);
    at += length;
  };
  const linkAt = (open) => readLink(source, open, (brackets ??= pairBrackets(source)).get(open), depth);

  while (at < source.length) {
    const plain = readAt(PLAIN, source, at);
    if (plain) {
      text += plain[0];
      at += plain[0].length;
      continue;
    }

    const ch = source[at];
    if (ch === '\\' && ESCAPABLE.test(source[at + 1] ?? '')) {
      text += source[at + 1];
      at += 2;
      continue;
    }
    if (ch === '\\' && source[at + 1] === '\n') {
      add({ t: 'br' }, 2);
      continue;
    }
    if (ch === '\n') {
      // Two spaces at the end of a line ask for a new one.
      if (source.startsWith('  ', at - 2)) {
        text = text.trimEnd();
        add({ t: 'br' }, 1);
      } else {
        if (source[at - 1] !== ' ') text += ' ';
        at += 1;
      }
      continue;
    }
    if (ch === '`') {
      const code = readCode(source, at);
      // A cut-off code span keeps its words and loses the stray tick.
      if (code.v === null) at += code.length;
      else add({ t: 'code', v: code.v }, code.length);
      continue;
    }
    if (ch === '[') {
      const wiki = readAt(WIKI, source, at);
      if (wiki) {
        add({ t: 'wiki', to: wiki[1].trim(), v: (wiki[2] ?? wiki[1]).trim() }, wiki[0].length);
        continue;
      }
      const link = linkAt(at);
      if (link) {
        const { href, length } = link;
        const c = link.c.length ? link.c : [{ t: 'text', v: shownUrl(href) }];
        // Relative paths point into someone else's folder, so they stay words instead of dead links.
        add(SAFE_LINK.test(href) ? { t: 'a', href, c } : { t: 'i', c }, length);
        continue;
      }
    }
    if (ch === '!' && source[at + 1] === '[') {
      const image = linkAt(at + 1);
      if (image) {
        // Pictures are never loaded. Their description stands in, or else the name of the file.
        const file = image.href.split(/[?#]/)[0].split('/').at(-1);
        add({ t: 'i', c: image.c.length ? image.c : [{ t: 'text', v: file }] }, image.length + 1);
        continue;
      }
    }
    if (ch === '<') {
      const angle = readAt(ANGLE_LINK, source, at);
      if (angle) {
        add({ t: 'a', href: angle[1], c: [{ t: 'text', v: angle[1] }] }, angle[0].length);
        continue;
      }
    }
    if ((ch === 'h' || ch === 'H') && !WORD.test(source[at - 1] ?? '')) {
      const bare = readAt(BARE_LINK, source, at);
      if (bare) {
        const href = trimUrl(bare[0]);
        add({ t: 'a', href, c: [{ t: 'text', v: shownUrl(href) }] }, href.length);
        continue;
      }
    }
    const marker = readAt(MARKER, source, at)?.[0];
    if (marker) {
      const end = opens(source, at, marker) ? endOf((ends ??= findEnds(source))[marker], at + marker.length) : null;
      if (end !== null) {
        add(wrap(marker, inline(source.slice(at + marker.length, end), depth + 1)), end + marker.length - at);
        continue;
      }
      if (marker.length > 1) {
        // Stored excerpts are often cut mid-sentence; a lone ** is noise, not content.
        at += marker.length;
        continue;
      }
    }
    text += ch;
    at += 1;
  }
  flush();
  return out;
}

/** The code span at `at`: its words, or null when it never closes, and how much of the text it takes. */
function readCode(source, at) {
  let from = at;
  while (source[from] === '`') from += 1;
  const ticks = source.slice(at, from);
  const end = source.indexOf(ticks, from);
  return end < 0 ? { v: null, length: ticks.length } : { v: source.slice(from, end).trim(), length: end + ticks.length - at };
}

function wrap(marker, c) {
  if (marker === '***') return { t: 'b', c: [{ t: 'i', c }] };
  if (marker === '~~') return { t: 's', c };
  return { t: marker.length === 2 ? 'b' : 'i', c };
}

/** Whether a marker can start emphasis: right before a word, and for `_` not in the middle of one. */
const opens = (source, at, marker) =>
  /\S/.test(source[at + marker.length] ?? ' ') && !(marker[0] === '_' && WORD.test(source[at - 1] ?? ' '));

/** Every place where emphasis can end, for each marker: right after a word and outside code. */
function findEnds(source) {
  const ends = { '*': [], '**': [], '***': [], _: [], __: [], '~~': [] };
  let at = 0;
  while (at < source.length) {
    const ch = source[at];
    if (ch === '\\') at += 2;
    else if (ch === '`') at += readCode(source, at).length;
    else if (ch === '*' || ch === '_' || ch === '~') {
      let run = 1;
      while (source[at + run] === ch) run += 1;
      const after = at + run;
      if (/\S/.test(source[at - 1] ?? ' ') && !(ch === '_' && WORD.test(source[after] ?? ' '))) {
        // In `**all of *this***` the last two close what was opened first.
        if (run % 2) ends[ch]?.push(after - 1);
        if (run > 1) ends[ch + ch].push(after - 2);
        if (run > 2) ends[ch.repeat(3)]?.push(after - 3);
      }
      at = after;
    } else at += 1;
  }
  return ends;
}

/** The first of the ends that leaves at least one character inside, or null. */
function endOf(ends, from) {
  let low = 0;
  let high = ends.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (ends[middle] > from) high = middle;
    else low = middle + 1;
  }
  return ends[low] ?? null;
}

/** For every `[` the place of the `]` that closes it. */
function pairBrackets(source) {
  const pairs = new Map();
  const open = [];
  for (let at = 0; at < source.length; at += 1) {
    if (source[at] === '\\') at += 1;
    else if (source[at] === '[') open.push(at);
    else if (source[at] === ']' && open.length) pairs.set(open.pop(), at);
  }
  return pairs;
}

/** Reads `[words](address)`, where `open` and `close` are the places of the two brackets. */
function readLink(source, open, close, depth) {
  if (close === undefined || source[close + 1] !== '(') return null;
  const [whole, href] = source[close + 2] === ')' ? ['()', ''] : (TARGET.exec(source.slice(close + 1, close + 1 + LONGEST_LINK)) ?? []);
  if (whole === undefined) return null;
  return { href, c: inline(source.slice(open + 1, close), depth + 1), length: close + 1 + whole.length - open };
}

const shownUrl = (href) => href.replace(/^https?:\/\/(www\.)?/i, '').replace(/\/$/, '');

/** An address without the punctuation of the sentence around it. */
function trimUrl(url) {
  let end = url.length;
  let open = 0;
  let closed = 0;
  for (const ch of url) {
    if (ch === '(') open += 1;
    if (ch === ')') closed += 1;
  }
  for (;;) {
    if (`.,;:!?'"*_~`.includes(url[end - 1])) end -= 1;
    else if (url[end - 1] === ')' && closed > open) {
      closed -= 1;
      end -= 1;
    } else return url.slice(0, end);
  }
}

// ---- back to text ----

function spansText(spans) {
  return spans
    .map((s) => (s.t === 'br' ? '\n' : s.v !== undefined ? s.v : spansText(s.c)))
    .join('');
}

function flatten(list) {
  return list
    .map((b) => {
      switch (b.t) {
        case 'code':
          return b.v;
        case 'hr':
          return '';
        case 'quote':
          return flatten(b.c);
        case 'ul':
        case 'ol':
          return b.items.map((item) => [spansText(item.c), flatten(item.sub)].filter(Boolean).join('\n')).join('\n');
        case 'table':
          return [b.head, ...b.rows].map((row) => row.map(spansText).join(' ')).join('\n');
        default:
          return spansText(b.c);
      }
    })
    .join('\n');
}

/** The words of one block, for finding the passage that answers a question. */
export const blockText = (block) => flatten([block]);
