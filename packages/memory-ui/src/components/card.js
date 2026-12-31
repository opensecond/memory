// A memory as a card: the spot it holds on the map, what it says, and where it belongs.

import { html, useEffect, useLayoutEffect, useRef, useState } from '../vendor/preact-htm.js';
import { canWrite } from '@opensecond/memory-client';
import { oneLine } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { clarity, Icon, IconButton, Moon, SpaceName, SpaceTag, When } from './bits.js';
import { Patch } from './map.js';
import { Marked, Prose } from './prose.js';

/** A card shows the first lines only, so it never has to read a long memory to its end. */
const CARD_TEXT = 1200;

const wordy = (memory) => memory.shelf && memory.shelf.toLowerCase() !== memory.title.toLowerCase();

export function MemoryCard({ memory, wanted = null, showShelf = true, onSelect = null }) {
  const store = useMemoryStore();
  const { hue, writable, open } = useMemory((s) => ({
    hue: s.hues[memory.space],
    writable: canWrite(s),
    open: s.route.open === memory.id,
  }));
  const said = clarity(memory.strength);
  const pick = () => {
    if (onSelect) onSelect(memory);
    else store.openMemory(memory.id);
  };
  return html`<article class="card" data-hue=${hue} data-open=${open} data-statement=${memory.statement}>
    <div class="card-map"><${Patch} id=${memory.id} /></div>
    ${memory.pinned && html`<span class="card-pin" title="Pinned"><${Icon} name="pin" size=${13} /></span>`}
    <div class="card-text">
      ${showShelf && wordy(memory) && html`<span class="card-shelf" dir="auto">${memory.shelf}</span>`}
      <h3 dir="auto"><button type="button" class="card-open" onClick=${pick}>
        <${Marked} text=${memory.title} wanted=${wanted} /></button></h3>
      ${!memory.statement && html`<div class="card-body"><${Prose} source=${memory.body.slice(0, CARD_TEXT)} wanted=${wanted} limit=${3} /></div>`}
    </div>
    <footer>
      <${SpaceTag} space=${memory.space} />
      <span class="card-when">${said !== 'Fresh' && html`<${Moon} strength=${memory.strength} size=${13} />${said},`} <${When} at=${memory.created_at} /></span>
    </footer>
    <${CardActions} memory=${memory} writable=${writable} />
  </article>`;
}

function CardActions({ memory, writable }) {
  const store = useMemoryStore();
  const [sure, setSure] = useState(false);
  if (sure) {
    return html`<div class="card-sure" role="alertdialog" aria-label="Forget this memory?" onMouseLeave=${() => setSure(false)}>
      <span>Forget this?</span>
      <button type="button" class="btn bad small" ref=${(b) => b?.focus()} onClick=${() => store.actions.forget(memory)}>Forget</button>
      <button type="button" class="btn quiet small" onClick=${() => setSure(false)}>Keep</button>
    </div>`;
  }
  return html`<div class="card-actions">
    ${writable && html`<${IconButton} name="pin" size=${16} label=${memory.pinned ? 'Unpin' : 'Pin'} aria-pressed=${memory.pinned} onClick=${() => store.actions.pin(memory)} />`}
    ${writable && html`<${IconButton} name="up" size=${16} label="Boost, so it stays fresh" onClick=${() => store.actions.boost(memory)} />`}
    <${IconButton} name="map" size=${16} label="Show on the map" onClick=${() => store.go('map', memory.id)} />
    ${writable && html`<${IconButton} name="bin" size=${16} label="Forget" onClick=${() => setSure(true)} />`}
  </div>`;
}

/** Rough height of a card, so columns come out even without measuring every card. */
const weight = (memory) => {
  const title = Math.ceil(memory.title.length / (memory.statement ? 27 : 32)) * (memory.statement ? 25 : 22);
  const body = memory.statement ? 0 : Math.min(118, Math.ceil(memory.text.length / 42) * 21) + 10;
  return 170 + title + body;
};

/** Cards in columns of even length, newest at the top, with more as you scroll. */
export function Masonry({ memories, wanted, showShelf, onSelect = null, page = 48 }) {
  const box = useRef(null);
  const end = useRef(null);
  const [columns, setColumns] = useState(3);
  const [count, setCount] = useState(page);

  useLayoutEffect(() => {
    const fit = () => setColumns(Math.max(1, Math.min(5, Math.floor((box.current.clientWidth + 16) / (288 + 16)))));
    const watcher = new ResizeObserver(fit);
    watcher.observe(box.current);
    fit();
    return () => watcher.disconnect();
  }, []);

  useEffect(() => {
    if (!end.current) return undefined;
    const watcher = new IntersectionObserver(([entry]) => entry.isIntersecting && setCount((n) => n + page), { rootMargin: '900px' });
    watcher.observe(end.current);
    return () => watcher.disconnect();
  }, [count, memories.length]);

  const stacks = Array.from({ length: columns }, () => ({ height: 0, cards: [] }));
  for (const memory of memories.slice(0, count)) {
    const shortest = stacks.reduce((a, b) => (b.height < a.height - 24 ? b : a));
    shortest.cards.push(memory);
    shortest.height += weight(memory);
  }
  return html`<div class="masonry" ref=${box} style=${{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
    ${stacks.map((stack) => html`<div class="column">
      ${stack.cards.map((memory) => html`<${MemoryCard} key=${memory.id} memory=${memory} wanted=${wanted} showShelf=${showShelf} onSelect=${onSelect} />`)}
    </div>`)}
    ${memories.length > count && html`<div ref=${end} class="masonry-end"></div>`}
  </div>`;
}

/** One line per memory, for lists beside other things. */
export function MemoryRow({ memory, wanted = null, onSelect = null }) {
  const store = useMemoryStore();
  const { hue, space } = useMemory((s) => ({ hue: s.hues[memory.space], space: s.space }));
  const pick = () => {
    if (onSelect) onSelect(memory);
    else store.openMemory(memory.id);
  };
  return html`<button type="button" class="row" data-hue=${hue} onClick=${pick}>
    <${Moon} strength=${memory.strength} size=${15} />
    <span class="row-text"><b dir="auto"><${Marked} text=${memory.title} wanted=${wanted} /></b>
      ${!memory.statement && html`<span dir="auto">${oneLine(memory.text.slice(0, 240))}</span>`}</span>
    <span class="row-side">${!space && html`<${SpaceName} space=${memory.space} />`}<${When} at=${memory.created_at} /></span>
  </button>`;
}
