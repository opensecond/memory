// Shows stored Markdown as a readable page. Text only ever becomes text nodes, never markup.

import { html, useMemo } from '../vendor/preact-htm.js';
import { inline, parse } from '@opensecond/memory-client/lib';
import { marks } from '@opensecond/memory-client/lib';
import { useMemoryStore } from '../context.js';
import { Icon } from './bits.js';

/** Plain text with the searched words marked. */
export const Marked = ({ text, wanted }) =>
  wanted?.length ? marks(text, wanted).map((run) => (run.hit ? html`<mark>${run.v}</mark>` : run.v)) : text;

function Spans({ spans, wanted }) {
  return spans.map((span) => {
    const inner = () => html`<${Spans} spans=${span.c} wanted=${wanted} />`;
    switch (span.t) {
      case 'b':
        return html`<strong>${inner()}</strong>`;
      case 'i':
        return html`<em>${inner()}</em>`;
      case 's':
        return html`<s>${inner()}</s>`;
      case 'code':
        return html`<code>${span.v}</code>`;
      case 'a':
        return html`<a href=${span.href} target="_blank" rel="noopener noreferrer">${inner()}</a>`;
      case 'wiki':
        return html`<${Wiki} to=${span.to} text=${span.v} />`;
      case 'br':
        return html`<br />`;
      default:
        return html`<${Marked} text=${span.v} wanted=${wanted} />`;
    }
  });
}

/** `[[a note]]` opens that memory when there is one, and stays readable when there is not. */
function Wiki({ to, text }) {
  const store = useMemoryStore();
  const target = store.named(to);
  return target
    ? html`<button type="button" class="wiki" onClick=${() => store.openMemory(target.id)}>${text === to ? target.title : text}</button>`
    : html`<span class="wiki">${text}</span>`;
}

function Block({ block, wanted }) {
  const spans = (c) => html`<${Spans} spans=${c} wanted=${wanted} />`;
  const nested = (blocks) => blocks.map((b) => html`<${Block} block=${b} wanted=${wanted} />`);
  switch (block.t) {
    case 'h':
      return block.level <= 2 ? html`<h3 dir="auto">${spans(block.c)}</h3>` : html`<h4 dir="auto">${spans(block.c)}</h4>`;
    case 'ul':
    case 'ol': {
      const items = block.items.map((item) =>
        item.done === null || item.done === undefined
          ? html`<li dir="auto">${spans(item.c)}${nested(item.sub)}</li>`
          : html`<li dir="auto" class="task" data-done=${item.done || undefined}>
              <span role="img" aria-label=${item.done ? 'Done' : 'Open'}>${item.done && html`<${Icon} name="check" size=${11} />`}</span>
              <span>${spans(item.c)}${nested(item.sub)}</span>
            </li>`,
      );
      return block.t === 'ul' ? html`<ul dir="auto">${items}</ul>` : html`<ol dir="auto" start=${block.start}>${items}</ol>`;
    }
    case 'code':
      return html`<pre dir="ltr" tabindex="0">${block.v}</pre>`;
    case 'quote':
      return html`<blockquote dir="auto">${nested(block.c)}</blockquote>`;
    case 'table':
      return html`<table>
        <thead><tr>${block.head.map((cell) => html`<th scope="col" dir="auto">${spans(cell)}</th>`)}</tr></thead>
        <tbody>${block.rows.map((row) => html`<tr>${row.map((cell) => html`<td dir="auto">${spans(cell)}</td>`)}</tr>`)}</tbody>
      </table>`;
    case 'hr':
      return html`<hr />`;
    default:
      return html`<p dir="auto">${spans(block.c)}</p>`;
  }
}

/** `limit` keeps the first blocks only, for cards. */
export function Prose({ source, wanted = null, limit = Infinity }) {
  const blocks = useMemo(() => parse(source), [source]);
  return html`<div class="prose">${blocks.slice(0, limit).map((block) => html`<${Block} block=${block} wanted=${wanted} />`)}</div>`;
}

/** One line of Markdown without block structure, for titles. */
export const Line = ({ text, wanted = null }) => html`<${Spans} spans=${inline(text)} wanted=${wanted} />`;
