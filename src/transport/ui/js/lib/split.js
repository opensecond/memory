// Finds the separate thoughts in a longer text, so pasted notes can become several memories.

import { headingText } from './markdown.js';

const FENCE = /^\s*(```|~~~)/;
const HEADING = /^\s{0,3}#{1,6}\s+(.+)$/;
const ITEM = /^(\s*)(?:[-*+•]|\d{1,3}[.)])\s+(?:\[[ xX]\]\s+)?(.+)$/;

/**
 * Each list item or paragraph becomes one part. A heading, or a short line such as "Office move"
 * above a list, becomes the topic of what follows.
 *
 * @returns `[{ text, topic }]`
 */
export function splitText(source) {
  const lines = String(source).replace(/\r\n?/g, '\n').split('\n');
  const parts = [];
  let topic = null;
  let open = null;
  let base = null;
  let fenced = false;

  const close = () => {
    const text = open?.lines.join('\n').trim();
    if (text && text.length > 2) parts.push({ text, topic: open.topic });
    open = null;
  };
  const start = (text, list) => {
    close();
    open = { lines: [text], topic, list };
  };

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (FENCE.test(line)) {
      fenced = !fenced;
      if (open) open.lines.push(line);
      else start(line, false);
      continue;
    }
    if (fenced) {
      open.lines.push(line);
      continue;
    }
    if (!line.trim()) {
      while (i + 1 < lines.length && !lines[i + 1].trim()) i += 1;
      const next = lines[i + 1] ?? '';
      const listed = ITEM.test(next);
      if (open?.list && !listed && /^\s{2,}/.test(next)) open.lines.push('');
      else if (!(listed && leads(open))) close();
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      close();
      topic = plainTopic(headingText(heading[1]));
      base = null;
      continue;
    }
    const item = ITEM.exec(line);
    if (item) {
      const depth = item[1].length;
      if (base === null || depth <= base + 1) {
        if (leads(open)) {
          topic = plainTopic(open.lines[0].trim().replace(/:$/, ''));
          open = null;
        }
        base ??= depth;
        start(item[2], true);
        continue;
      }
    }
    if (open) open.lines.push(open.list ? line.slice(Math.min(2, line.search(/\S/))) : line.trim());
    else start(line.trim(), false);
  }
  close();
  return parts;
}

/** Whether a paragraph is really the name of the list below it. */
const leads = (open) =>
  Boolean(open) && !open.list && open.lines.length === 1 &&
  (/:$/.test(open.lines[0].trim()) ? open.lines[0].length < 80 : open.lines[0].length < 48 && !/[.!?؟,;]$/.test(open.lines[0].trim()));

const plainTopic = (text) => text.replace(/[*_`#]+/g, '').trim() || null;
