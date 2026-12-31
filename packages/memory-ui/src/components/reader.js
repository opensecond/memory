// One memory, opened beside the page: what it says, how fresh it is, what it is connected to, and
// how it changed.

import { canWrite, count, KINDS, kindOf } from '@opensecond/memory-client';
import { ago, clip, fullDate, lasts, origin, search, shortDate } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useLayoutEffect, useRef, useState } from '../vendor/preact-htm.js';
import { clarity, Icon, IconButton, Keys, Menu, MenuItem, modKey, Moon, SpaceTag, useGrow } from './bits.js';
import { Patch } from './map.js';
import { Prose } from './prose.js';

export function Reader({ memoryId = undefined, onClose = null, inline = false } = {}) {
  const store = useMemoryStore();
  const { memory, open, page } = useMemory((s) => {
    const id = memoryId !== undefined ? memoryId : s.route.open;
    return { memory: id ? s.byId.get(id) : null, open: id, page: s.route.page };
  });
  const panel = useRef(null);
  const close = () => {
    if (onClose) onClose();
    else store.closeMemory();
  };

  useEffect(() => {
    if (!open || inline) return undefined;
    const before = document.activeElement;
    const leave = (e) => {
      if (e.key !== 'Escape' || e.defaultPrevented || document.querySelector('dialog[open]')) return;
      if (/^(INPUT|TEXTAREA)$/.test(document.activeElement?.tagName) && !panel.current?.contains(document.activeElement)) return;
      close();
    };
    const aside = (e) =>
      e.target.closest?.('main') &&
      !e.target.closest?.('button, a, label, input, summary, canvas, .card, .question') &&
      close();
    document.addEventListener('keydown', leave);
    document.addEventListener('click', aside);
    return () => {
      document.removeEventListener('keydown', leave);
      document.removeEventListener('click', aside);
      if (before?.isConnected) before.focus({ preventScroll: true });
    };
  }, [Boolean(open), inline]);

  useEffect(() => {
    if (!memory || inline) return;
    panel.current?.scrollTo?.(0, 0);
    panel.current?.focus?.({ preventScroll: true });
  }, [memory?.id, inline]);

  if (!open) return null;
  const cls = inline ? 'reader osm-reader-inline' : 'reader';
  return html`<aside class=${cls} ref=${panel} tabindex="-1" aria-label=${memory ? memory.title : 'Memory'}>
    ${memory ? html`<${Page} key=${memory.id} memory=${memory} page=${page} inline=${inline} onClose=${close} />` : html`<${Gone} onClose=${close} />`}
  </aside>`;
}

function Gone({ onClose }) {
  return html`<div class="reader-gone">
    <h2>This memory is gone</h2>
    <p>It was forgotten, or replaced by a newer version.</p>
    <button type="button" class="btn line" onClick=${onClose}>Close</button>
  </div>`;
}

function Page({ memory, page, inline = false, onClose }) {
  const store = useMemoryStore();
  const { hue, writable } = useMemory((s) => ({ hue: s.hues[memory.space], writable: canWrite(s) }));
  const [editing, setEditing] = useState(false);
  const wordy = memory.shelf && memory.shelf.toLowerCase() !== memory.title.toLowerCase();
  return html`<div class="reader-page" data-hue=${hue}>
    <div class="reader-bar">
      ${!inline && html`<${IconButton} name="close" label="Close" onClick=${onClose} />`}
      <span class="grow"></span>
      ${writable && html`<${IconButton} name="pin" label=${memory.pinned ? 'Unpin' : 'Pin, so your apps see it first'} aria-pressed=${memory.pinned} onClick=${() => store.actions.pin(memory)} />`}
      ${writable && memory.status === 'active' && html`<${IconButton} name="edit" label="Edit" onClick=${() => setEditing(true)} />`}
      <${IconButton} name="copy" label="Copy text" onClick=${() => store.actions.copy(memory.value)} />
      ${page !== 'map' && html`<${IconButton} name="map" label="Show on the map" onClick=${() => store.go('map', memory.id)} />`}
    </div>
    ${page !== 'map' && html`<div class="reader-map"><${Patch} id=${memory.id} zoom=${1.5} names=${true} /></div>`}
    <header>
      <p class="eyebrow"><${SpaceTag} space=${memory.space} />${wordy && html`<span class="step" dir="auto">${memory.shelf}</span>`}</p>
      ${!memory.statement && html`<h2 dir="auto">${memory.title}</h2>`}
    </header>
    ${editing
      ? html`<${Editor} memory=${memory} onDone=${() => setEditing(false)} />`
      : html`<div class=${memory.statement ? 'reader-say' : 'reader-body'}><${Prose} source=${memory.body} /></div>`}
    ${memory.status === 'contested' && html`<p class="reader-note"><${Icon} name="scale" /> Another memory says something different. Settle it on the Home page.</p>`}
    <p class="reader-from">${origin(memory)} <time title=${fullDate(memory.created_at)}>${shortDate(memory.created_at)}</time>.</p>
    <${Strength} memory=${memory} writable=${writable} />
    <${Connections} memory=${memory} writable=${writable} />
    <${Versions} memory=${memory} writable=${writable && memory.status === 'active'} />
    <${Details} memory=${memory} />
    ${writable && html`<${Forget} memory=${memory} />`}
  </div>`;
}

function Editor({ memory, onDone }) {
  const store = useMemoryStore();
  const [text, setText] = useState(memory.value);
  const [busy, setBusy] = useState(false);
  const field = useRef(null);
  useGrow(field, text);
  useLayoutEffect(() => {
    field.current.focus();
    field.current.setSelectionRange(text.length, text.length);
  }, []);
  const save = async () => {
    if (!text.trim() || busy) return;
    if (text.trim() === memory.value.trim()) return onDone();
    setBusy(true);
    const saved = await store.actions.revise(memory, text);
    if (saved) onDone();
    else setBusy(false);
  };
  return html`<div class="editor">
    <textarea ref=${field} dir="auto" value=${text} aria-label="Text of this memory" spellcheck="true"
      onInput=${(e) => setText(e.currentTarget.value)}
      onKeyDown=${(e) => {
        if (e.key === 'Enter' && modKey(e)) save();
        if (e.key === 'Escape') { e.preventDefault(); onDone(); }
      }}></textarea>
    <div class="editor-foot">
      <span>The old wording is kept.</span>
      <button type="button" class="btn quiet small" onClick=${onDone}>Cancel</button>
      <button type="button" class="btn small" disabled=${busy || !text.trim()} onClick=${save}>Save <${Keys} keys="mod enter" /></button>
    </div>
  </div>`;
}

function Strength({ memory, writable }) {
  const store = useMemoryStore();
  const hue = useMemory((s) => s.hues[memory.space]);
  const now = Date.now() / 1000;
  const used = memory.last_recalled_at ? `Last used ${ago(memory.last_recalled_at)}.` : 'No app has needed it yet.';
  const next = memory.next_due_at;
  const rest = next && next > now ? `Stays fresh ${lasts(next)}.` : 'Boost it if it still matters.';
  return html`<section class="strength" data-hue=${hue}>
    <${Moon} strength=${memory.strength} size=${38} />
    <div><b>${clarity(memory.strength)}</b><p>${used} ${rest}</p></div>
    ${writable && html`<button type="button" class="btn line small" onClick=${() => store.actions.boost(memory)}>Boost</button>`}
  </section>`;
}

function Connections({ memory, writable }) {
  const store = useMemoryStore();
  const { links, near, basis, byId, ideas } = useMemory((s) => ({
    links: s.links,
    near: s.near,
    basis: s.basis[memory.space],
    byId: s.byId,
    ideas: s.ideas,
  }));
  const mine = links.filter((l) => l.from === memory.id || l.to === memory.id);
  const groups = new Map();
  for (const l of mine) {
    const out = l.from === memory.id;
    const verb = kindOf(l.kind)[out ? 'out' : 'back'];
    const other = byId.get(out ? l.to : l.from) ?? ideas.get(out ? l.to : l.from);
    if (!other) continue;
    if (!groups.has(verb)) groups.set(verb, []);
    groups.get(verb).push({ link: l, other });
  }
  const linked = new Set(mine.flatMap((l) => [l.from, l.to]));
  const close = near
    .filter((pair) => pair.a === memory.id || pair.b === memory.id)
    .map((pair) => ({ ...pair, other: byId.get(pair.a === memory.id ? pair.b : pair.a) }))
    .filter((pair) => pair.other && !linked.has(pair.other.id))
    .sort((a, b) => b.similarity - a.similarity)
    .slice(0, 4);
  if (!mine.length && !close.length && !writable) return null;

  return html`<section class="connections">
    <h3>Connections</h3>
    ${[...groups].map(([verb, items]) => html`<div class="tie-group"><span class="verb">${verb}</span><div>
      ${items.map(({ link: l, other }) => html`<${Tie} other=${other} note=${l.rationale}>
        ${writable && html`<${IconButton} name="close" size=${14} label="Remove this link" onClick=${() => store.actions.unlink(l)} />`}
      <//>`)}</div></div>`)}
    ${close.length > 0 && html`<div class="tie-group" data-soft="true"><span class="verb">${basis === 'words' ? 'Shares words with' : 'Close in meaning'}</span><div>
      ${close.map(({ other }) => html`<${Tie} other=${other}>
        ${writable && html`<${KindMenu} onPick=${(kind) => store.actions.link({ space: memory.space, from: memory.id, to: other.id, kind })} />`}
      <//>`)}</div></div>`}
    ${writable && html`<${LinkFinder} memory=${memory} linked=${linked} />`}
  </section>`;
}

function Tie({ other, note, children }) {
  const store = useMemoryStore();
  const s = store.get();
  const known = s.byId.has(other.id);
  return html`<div class="tie" data-hue=${s.hues[other.space]}>
    ${known
      ? html`<button type="button" class="tie-open" onClick=${() => store.openMemory(other.id)}><${Moon} strength=${other.strength} size=${13} /><span dir="auto">${other.title}</span></button>`
      : html`<span class="tie-open"><i class="hollow"></i><span dir="auto">${other.title}</span></span>`}
    ${children}
    ${note && html`<p dir="auto">${note}</p>`}
  </div>`;
}

export function KindMenu({ onPick, label = 'Link' }) {
  return html`<${Menu} label="Choose how they are linked" align="end" triggerCls="btn line small" trigger=${label}>
    ${(close) => html`<p class="menu-title">This memory…</p>
      ${KINDS.map((kind) => html`<${MenuItem} onClick=${() => { close(); onPick(kind.id); }}>${kind.out.toLowerCase()}<//>`)}`}
  <//>`;
}

function LinkFinder({ memory, linked }) {
  const store = useMemoryStore();
  const [open, setOpen] = useState(false);
  const [text, setText] = useState('');
  if (!open) {
    return html`<button type="button" class="add-link" onClick=${() => setOpen(true)}><${Icon} name="plus" size=${15} /> Link another memory</button>`;
  }
  const pool = store.get().memories.filter((m) => m.space === memory.space && m.id !== memory.id && !linked.has(m.id));
  const found = (text.trim() ? search(pool, text) : pool).slice(0, 5);
  return html`<div class="finder">
    <input type="search" dir="auto" placeholder="Find a memory to link" aria-label="Find a memory to link" value=${text}
      ref=${(field) => field && !text && field.focus()} onInput=${(e) => setText(e.currentTarget.value)}
      onKeyDown=${(e) => { if (e.key === 'Escape') { e.preventDefault(); setOpen(false); } }} />
    ${found.map((other) => html`<${Tie} key=${other.id} other=${other}>
      <${KindMenu} onPick=${(kind) => { setOpen(false); setText(''); store.actions.link({ space: memory.space, from: memory.id, to: other.id, kind }); }} />
    <//>`)}
    ${!found.length && html`<p class="empty">${pool.length ? 'Nothing matches that.' : 'There is no other memory in this Space yet.'}</p>`}
  </div>`;
}

function Versions({ memory, writable }) {
  const store = useMemoryStore();
  const [trail, setTrail] = useState(null);
  useEffect(() => {
    const stop = new AbortController();
    store.client
      .factTrail({ space: memory.space, fact_id: memory.id }, { signal: stop.signal })
      .then(setTrail)
      .catch(() => {});
    return () => stop.abort();
  }, [store, memory.id, memory.updated_at]);
  const older = (trail?.versions ?? []).filter((v) => v.id !== memory.id && v.status !== 'contested');
  if (!older.length) return null;
  return html`<section class="versions">
    <h3>${count(older.length, 'earlier version')}</h3>
    <ol>${older.map((version) => html`<${Version} key=${version.id} version=${version} onRestore=${writable && version.status === 'superseded' && (() => store.actions.revise(memory, version.value))} />`)}</ol>
  </section>`;
}

function Version({ version, onRestore }) {
  const [open, setOpen] = useState(false);
  const gone = version.status === 'retracted';
  return html`<li>
    <button type="button" aria-expanded=${open} disabled=${gone} onClick=${() => setOpen(!open)}>
      <time title=${fullDate(version.created_at)}>${shortDate(version.created_at)}</time>
      <span dir="auto">${gone ? 'Forgotten' : clip(version.value.replace(/[#*`_]+/g, '').replace(/\s+/g, ' ').trim(), 90)}</span>
      ${!gone && html`<${Icon} name="down" size=${15} />`}
    </button>
    ${open && html`<div class="version-body"><${Prose} source=${version.value} />
      ${onRestore && html`<button type="button" class="btn line small" onClick=${onRestore}>Use this wording again</button>`}</div>`}
  </li>`;
}

function Details({ memory }) {
  const rows = [
    ['Category', memory.category],
    ['Tags', memory.tags.join(', ')],
    ['Source', memory.source],
    ['Evidence', memory.evidence],
    ['True from', memory.valid_from && memory.valid_from !== memory.created_at ? fullDate(memory.valid_from) : null],
    ['True until', memory.valid_until ? fullDate(memory.valid_until) : null],
    ['Times used', memory.review_count ? String(memory.review_count) : null],
    ['Slot', memory.slot_key],
    ['ID', memory.id],
  ].filter(([, value]) => value);
  return html`<details class="details">
    <summary>Details <${Icon} name="down" size=${15} /></summary>
    <dl>${rows.map(([name, value]) => html`<dt>${name}</dt><dd dir="auto" class=${name === 'ID' || name === 'Slot' ? 'mono' : ''}>${value}</dd>`)}</dl>
  </details>`;
}

function Forget({ memory }) {
  const store = useMemoryStore();
  const [sure, setSure] = useState(false);
  if (!sure) return html`<button type="button" class="btn quiet forget" onClick=${() => setSure(true)}><${Icon} name="bin" size=${16} /> Forget everywhere</button>`;
  return html`<div class="forget-sure" role="alertdialog" aria-label="Forget this memory everywhere?">
    <p><b>Forget this everywhere?</b> Your apps stop seeing it right away, and its links go too. A crossed-out copy stays in the database file on this computer.</p>
    <div><button type="button" class="btn bad small" ref=${(b) => b?.focus()} onClick=${() => store.actions.forget(memory)}>Forget it</button>
      <button type="button" class="btn quiet small" onClick=${() => setSure(false)}>Keep it</button></div>
  </div>`;
}
