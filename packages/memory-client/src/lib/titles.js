// Turns what agents and importers store ("release-notes — 2. Signing (`a1b2c3`)") into something a
// person would write on a card, and says where a memory came from in plain words.

import { headingText, inlineText, toText } from './markdown.js';

const ACRONYMS = new Set(
  'ai api aws cdn ci cli cpu crm css csv db dns gpu html http https id ios ip json jwt llm mcp ocr os pc pdf pr qa rag sdk seo sql ssh sso svg tls ui uri url usb ux vm vpn xml yaml'.split(' '),
);

/** `release-notes_v2` becomes `Release notes v2`; names that already read well stay as they are. */
export function humanise(slug) {
  const raw = String(slug ?? '').trim();
  if (/\s/.test(raw) || /[/:.@]/.test(raw)) return raw;
  const words = raw.split(/[-_]+/).filter(Boolean);
  if (words.length < 2 && raw !== raw.toUpperCase()) return capitalise(raw);
  return words
    .map((word, i) => {
      const lower = word.toLowerCase();
      if (ACRONYMS.has(lower)) return lower.toUpperCase().replace('IOS', 'iOS');
      const settled = word === word.toUpperCase() ? lower : word;
      return i === 0 ? capitalise(settled) : settled;
    })
    .join(' ');
}

const capitalise = (word) => word.charAt(0).toUpperCase() + word.slice(1);

const LONGEST_TITLE = 240;

const importedFrom = (source) => /^import:(.+)$/.exec(source ?? '')?.[1] ?? null;

/**
 * Reads one stored memory the way it should be shown.
 *
 * `statement` is true when the memory is a single short thought, so its text is its own headline.
 */
export function describe(memory) {
  const raw = (memory.title ?? '').trim();
  const file = importedFrom(memory.source);
  const stem = file?.replace(/^.*\//, '').replace(/\.(md|mdx|markdown|txt)$/i, '');
  const body = (memory.value ?? '').trim();
  const text = toText(body);
  let title = inlineText(raw);
  let shelf = null;

  if (stem) {
    shelf = humanise(stem);
    const parts = /^(.+?) — (.+)$/s.exec(raw);
    if (parts && parts[1].toLowerCase() === stem.toLowerCase()) title = inlineText(parts[2]);
    if (title.toLowerCase() === stem.toLowerCase()) title = shelf;
  } else if (namesATopic(memory) && !sameWords(memory.subject, raw)) {
    shelf = /[A-Z\s/]/.test(memory.subject) ? memory.subject : humanise(memory.subject);
  }

  const cut = /(\.\.\.|…)$/.test(raw) ? inlineText(raw.replace(/(\.\.\.|…)$/, '')) : null;
  if (cut && text.startsWith(cut)) title = firstSentence(text);
  title = clip(title, LONGEST_TITLE) || firstSentence(text) || 'Untitled';

  const statement = text.length <= 220 && !text.includes('\n') && (sameWords(title, text) || text.startsWith(title.replace(/…$/, '')));
  return { title, shelf, text, body: withoutOwnHeading(body, title), statement, label: shortLabel(title) };
}

/** A subject nobody chose is just the first words of the text, which makes a poor topic. */
const namesATopic = ({ subject, attribute }) =>
  Boolean(subject) && !/^note(_|\d|$)/.test(attribute ?? '') && !/(\.\.\.|…)$/.test(subject) && subject.trim().split(/\s+/).length <= 5;

const sameWords = (a, b) => squash(a) === squash(b);
const squash = (s) => String(s ?? '').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');

/** Drops a leading heading that only repeats the title. */
function withoutOwnHeading(body, title) {
  const [line] = body.split('\n', 1);
  const heading = /^\s{0,3}#{1,6}\s+(.+)$/.exec(line);
  return heading && sameWords(inlineText(headingText(heading[1])), title) ? body.slice(line.length).trim() : body;
}

function firstSentence(text) {
  const line = text.split('\n')[0].trim();
  const sentence = /^.{12,140}?[.!?؟](?=\s|$)/u.exec(line)?.[0] ?? line;
  return clip(sentence.replace(/[.]$/, ''), 110);
}

/** The stored title of a memory whose text is no longer at hand. */
export const plainTitle = (title) => inlineText(title).replace(/\s*\.\.\.$/, '…');

/** A name short enough to sit beside a point on the map. */
export function shortLabel(title, limit = 34) {
  let label = title.replace(/^\s*\d{1,2}[.)]\s+/, '').trim();
  const cut = label.search(/ \(|: | — | – | \/ | \| |; | = /);
  if (cut >= 4) label = label.slice(0, cut);
  return clip(label.replace(/[\s,.;:–—-]+$/, ''), limit);
}

/** Shortens text at a word boundary. */
export function clip(text, limit) {
  if (text.length <= limit) return text;
  const slice = text.slice(0, limit - 1);
  const space = slice.lastIndexOf(' ');
  return `${(space > limit * 0.55 ? slice.slice(0, space) : slice).replace(/[\s,.;:–—(-]+$/, '')}…`;
}

const TRUST = {
  owner: 'You said so',
  owner_confirmed: 'You confirmed it',
  assistant: 'An assistant noted it',
  external: 'From an outside source',
};

export const trust = (authority) => TRUST[authority] ?? TRUST.assistant;

const APPS = {
  antigravity: 'Antigravity',
  chatgpt: 'ChatGPT',
  claude: 'Claude',
  'claude-code': 'Claude Code',
  'claude-desktop': 'Claude',
  codex: 'Codex',
  cursor: 'Cursor',
  gemini: 'Gemini',
  'gemini-cli': 'Gemini CLI',
  't3-code': 'T3 Code',
  t3code: 'T3 Code',
  windsurf: 'Windsurf',
  zed: 'Zed',
};

/** How a memory got here, as the start of a sentence that ends with a date. */
export function origin({ source: raw, authority }) {
  const source = (raw ?? '').trim();
  const file = importedFrom(source);
  if (file) return `Imported from ${file} on`;
  if (source === 'ui') return 'You wrote this here on';
  if (source === 'ui:ingest') return 'You pasted this here on';
  if (source === 'cli') return 'Added in the terminal on';
  const app = APPS[source.toLowerCase()] ?? (/^[\w. -]{2,24}$/.test(source) && !/^(mcp|ingest|assistant|hook|agent)\b/i.test(source) ? humanise(source) : null);
  if (authority === 'owner') return `You told ${app ?? 'one of your apps'} on`;
  if (authority === 'owner_confirmed') return `You confirmed it in ${app ?? 'one of your apps'} on`;
  if (authority === 'external') return `${app ?? 'One of your apps'} read it somewhere on`;
  return `${app ?? 'One of your apps'} noted it on`;
}

/** Several lines as one, for lists: sentences follow each other, list items get a dot between. */
export function oneLine(text) {
  const lines = text.split('\n');
  const glue = (before) => ('.!?:؟…'.includes(before.at(-1) ?? '.') ? ' ' : ' · ');
  return lines.map((line, i) => (i ? glue(lines[i - 1]) + line : line)).join('');
}
