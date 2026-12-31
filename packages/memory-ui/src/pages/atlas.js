// The map on its own page: pan, zoom, pick a memory, or drag from one to another to link them.

import { canWrite, count, KINDS } from '@opensecond/memory-client';
import { search } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useMemo, useRef, useState } from '../vendor/preact-htm.js';
import { Icon, IconButton, Moon, PHONE, SpaceTag, useMedia } from '../components/bits.js';
import { MapCanvas } from '../components/map.js';
import { Shore } from '../components/pictures.js';

export function Atlas() {
  const store = useMemoryStore();
  const { memories, links, space, selected, writable, scene } = useMemory((s) => ({
    memories: s.memories,
    links: s.links,
    space: s.space,
    selected: s.route.open,
    writable: canWrite(s),
    scene: s.scene,
  }));
  const phone = useMedia(PHONE);
  const chart = useRef(null);
  const [text, setText] = useState('');
  const [threads, setThreads] = useState(() => store.recall('threads', true));
  const [pair, setPair] = useState(null);

  const hits = useMemo(() => {
    if (text.trim().length < 2) return null;
    const pool = space ? memories.filter((m) => m.space === space) : memories;
    return new Map(search(pool, text).slice(0, 12).map((m, i) => [m.id, i + 1]));
  }, [text, memories, space]);
  const chosen = scene?.byId.has(selected) ? selected : null;
  const insets = phone ? { top: 70, bottom: 24 } : { left: 20, right: selected ? 580 : 20, top: 78, bottom: 64 };
  const focus = hits?.size
    ? { key: `hits ${[...hits.keys()].join()}`, ids: [...hits.keys()], closest: 1.4 }
    : chosen
      ? { key: `one ${chosen}`, ids: [chosen, ...scene.neighbours.get(chosen)], closest: 1.5 }
      : { key: `all ${space} ${Boolean(selected)}` };

  if (!memories.length) {
    return html`<main class="atlas"><div class="atlas-empty"><${Shore} /><h1>The map starts with one memory</h1>
      ${writable && html`<button type="button" class="btn" onClick=${() => store.compose()}><${Icon} name="plus" size=${17} /> Remember something</button>`}</div></main>`;
  }
  return html`<main class="atlas">
    <${MapCanvas} label=${`Map of ${count(memories.length, 'memory')}. Use the arrow keys to walk between them and Enter to open one.`}
      view=${{ hits, space: hits ? null : space, selected: chosen, insets, threads }} focus=${focus} still=${Boolean(pair)}
      onReady=${(c) => { chart.current = c; }}
      onPick=${(id, idea) => {
        setPair(null);
        if (!id) store.closeMemory();
        else if (idea) writable && store.compose({ idea: store.get().ideas.get(id) });
        else store.openMemory(id);
      }}
      onLand=${(land) => store.set({ space: land === space ? null : land })}
      onLink=${writable ? setPair : undefined} />
    <div class="atlas-top">
      <label class="atlas-find"><${Icon} name="search" size=${17} />
        <input type="search" dir="auto" placeholder="Find on the map" aria-label="Find on the map" value=${text} onInput=${(e) => setText(e.currentTarget.value)}
          onKeyDown=${(e) => { if (e.key === 'Enter' && hits?.size) store.openMemory([...hits.keys()][0]); if (e.key === 'Escape') setText(''); }} />
        ${hits && html`<small role="status">${hits.size || 'none'}</small>`}
      </label>
      ${space && !store.get().lockedSpace && html`<button type="button" class="atlas-space" onClick=${() => store.set({ space: null })}><${SpaceTag} space=${space} /><${Icon} name="close" size=${14} /></button>`}
    </div>
    <${Legend} links=${links.length} threads=${threads} writable=${writable} onThreads=${() => { store.keep('threads', !threads); setThreads(!threads); }} />
    <div class="atlas-zoom">
      <${IconButton} name="plus" label="Zoom in" onClick=${() => chart.current?.zoomBy(1.4)} />
      <${IconButton} name="minus" label="Zoom out" onClick=${() => chart.current?.zoomBy(1 / 1.4)} />
      <${IconButton} name="fit" label="Show everything" onClick=${() => { setText(''); store.set({ space: null }); chart.current?.frame({ space: null }); }} />
    </div>
    ${pair && html`<${PairMenu} pair=${pair} onDone=${() => setPair(null)} />`}
  </main>`;
}

function Legend({ links, threads, writable, onThreads }) {
  const words = useMemory((s) => Object.values(s.basis).includes('words') && !Object.values(s.basis).includes('embeddings'));
  return html`<div class="legend">
    <span data-hue="0"><${Moon} strength=${1} size=${13} /><${Moon} strength=${0.62} size=${13} /><${Moon} strength=${0.42} size=${13} /> A moon wanes when nobody uses a memory</span>
    <span><i class="line"></i> Linked${!links && writable ? ': drag from one memory to another' : ''}</span>
    <button type="button" aria-pressed=${threads} onClick=${onThreads}><i class="thread"></i> ${words ? 'Shares words' : 'Close in meaning'}</button>
  </div>`;
}

function PairMenu({ pair, onDone }) {
  const store = useMemoryStore();
  const s = store.get();
  const name = (id) => s.byId.get(id)?.title ?? s.ideas.get(id)?.title ?? '';
  const from = s.byId.get(pair.from) ?? s.ideas.get(pair.from);
  const style = { left: `${Math.min(pair.x + 12, innerWidth - 300)}px`, top: `${Math.max(20, Math.min(pair.y - 40, innerHeight - 420))}px` };
  return html`<div class="pair" style=${style} role="dialog" aria-label="Link two memories" onKeyDown=${(e) => { if (e.key === 'Escape') { e.preventDefault(); onDone(); } }}>
    <p dir="auto">${name(pair.from)}</p>
    <div role="menu">${KINDS.map((kind, i) => html`<button type="button" role="menuitem" ref=${(b) => { if (i === 0 && b && !b.dataset.met) { b.dataset.met = '1'; b.focus(); } }}
      onClick=${() => { store.actions.link({ space: from.space, from: pair.from, to: pair.to, kind: kind.id }); onDone(); }}>${kind.out.toLowerCase()}</button>`)}</div>
    <p dir="auto">${name(pair.to)}</p>
    <button type="button" class="btn quiet small" onClick=${onDone}>Cancel</button>
  </div>`;
}
