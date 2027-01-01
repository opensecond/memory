// Choosing a Space: the switcher in the top bar, and the picker while writing.

import { html, useState } from '../../../vendor/preact-htm.js';
import { useMemory, useMemoryStore } from '../context.js';
import { Count, Icon, Menu, MenuItem, SpaceName } from './bits.js';

/** Counts what each Space really shows, which can differ from the service's own totals. */
function sizes(memories) {
  const counts = new Map();
  for (const memory of memories) counts.set(memory.space, (counts.get(memory.space) ?? 0) + 1);
  return counts;
}

export function SpaceSwitcher() {
  const store = useMemoryStore();
  const { space, spaces, hues, memories, lockedSpace } = useMemory((s) => ({
    space: s.space,
    spaces: s.spaces,
    hues: s.hues,
    memories: s.memories,
    lockedSpace: s.lockedSpace,
  }));
  if (!spaces.length || lockedSpace) return null;
  const counts = sizes(memories);
  const show = (next, close) => {
    close();
    store.set({ space: next });
  };
  return html`<${Menu} label=${`Showing ${space ?? 'all Spaces'}. Choose a Space`} triggerCls="switcher" trigger=${html`
      ${space ? html`<span class="dot" data-hue=${hues[space]}></span><${SpaceName} space=${space} />` : html`<${Cluster} /><span class="space-name">All Spaces</span>`}
      <${Icon} name="down" size=${15} />`}>
    ${(close) => html`
      <${MenuItem} on=${!space} onClick=${() => show(null, close)}><${Cluster} /><span class="grow">All Spaces</span><${Count} n=${memories.length} /><//>
      <hr />
      ${spaces.map((s) => html`<${MenuItem} key=${s.space} on=${s.space === space} onClick=${() => show(s.space, close)}>
        <span class="dot" data-hue=${hues[s.space]}></span><span class="grow"><${SpaceName} space=${s.space} /></span><${Count} n=${counts.get(s.space) ?? 0} />
      <//>`)}`}
  <//>`;
}

/** The first three Spaces' colours, standing for all of them. */
function Cluster() {
  const { spaces, hues } = useMemory((s) => ({ spaces: s.spaces, hues: s.hues }));
  return html`<span class="cluster">${spaces.slice(0, 3).map((s) => html`<span class="dot" data-hue=${hues[s.space]}></span>`)}</span>`;
}

export function SpacePicker({ value, onPick }) {
  const { spaces, hues } = useMemory((s) => ({ spaces: s.spaces, hues: s.hues }));
  const [fresh, setFresh] = useState('');
  const isNew = !spaces.some((s) => s.space === value);
  return html`<${Menu} label=${`Save in ${value}. Choose a Space`} cls="up" triggerCls="switcher" trigger=${html`
      <span class="dot" data-hue=${hues[value] ?? 8}></span><${SpaceName} space=${value} /><${Icon} name="down" size=${15} />`}>
    ${(close) => {
      const pick = (space) => {
        close();
        onPick(space);
      };
      return html`
        ${isNew && html`<${MenuItem} on=${true} onClick=${close}><span class="dot"></span><span class="grow">${value}</span><small>new</small><//>`}
        ${spaces.map((s) => html`<${MenuItem} key=${s.space} on=${s.space === value} onClick=${() => pick(s.space)}>
          <span class="dot" data-hue=${hues[s.space]}></span><span class="grow"><${SpaceName} space=${s.space} /></span>
        <//>`)}
        <hr />
        <label class="menu-new"><${Icon} name="plus" size=${15} />
          <input type="text" placeholder="New Space" aria-label="Name of a new Space" value=${fresh} maxlength="48"
            onInput=${(e) => setFresh(e.currentTarget.value.toLowerCase().replace(/[^a-z0-9:._-]+/g, '-').replace(/^[^a-z0-9]+/, ''))}
            onKeyDown=${(e) => { if (e.key === 'Enter' && fresh.trim()) { e.preventDefault(); e.stopPropagation(); pick(fresh.trim()); setFresh(''); } }} />
        </label>`;
    }}
  <//>`;
}
