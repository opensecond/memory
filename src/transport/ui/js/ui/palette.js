// The bar behind Command K: find a memory, ask, write something down, or go somewhere.

import { html, useEffect, useMemo, useRef, useState } from '../../vendor/preact-htm.js';
import { fold, search, terms } from '../lib/words.js';
import { ask, canWrite, get, go, openMemory, set, use } from '../state.js';
import { useRecall } from './answers.js';
import { Icon, Keys, Modal, modKey, Moon, SpaceName } from './bits.js';
import { compose } from './composer.js';
import { Marked } from './prose.js';

export const openPalette = (text = '') => set({ palette: { text }, composer: null });
const close = () => set({ palette: null });

export function Palette() {
  const palette = use((s) => s.palette);
  return palette && html`<${Bar} first=${palette.text} />`;
}

/** Everything that can be done from here, besides opening a memory. */
function commands() {
  const { spaces, space, hues } = get();
  const visit = (page) => () => {
    close();
    go(page);
  };
  const dark = document.documentElement.dataset.theme === 'dark';
  return [
    canWrite(get()) && { key: 'new', icon: 'plus', label: 'Remember something', words: 'new add write capture note', run: () => compose() },
    canWrite(get()) && { key: 'rule', icon: 'check', label: 'Add a rule for your apps', words: 'lesson always never', run: () => compose({ kind: 'rule' }) },
    { key: 'home', icon: 'home', label: 'Home', words: 'start ask', run: () => { set({ ask: '' }); visit('start')(); } },
    { key: 'memories', icon: 'cards', label: 'Memories', words: 'all list browse', run: visit('memories') },
    { key: 'map', icon: 'map', label: 'Map', words: 'graph constellation links', run: visit('map') },
    { key: 'connect', icon: 'plug', label: 'Connect an app', words: 'mcp setup claude codex cursor t3 zed install', run: visit('connect') },
    { key: 'engine', icon: 'engine', label: 'How it thinks', words: 'engine modules pipeline shadow stages settings', run: visit('engine') },
    { key: 'history', icon: 'clock', label: 'What changed', words: 'history revisions timeline log', run: visit('history') },
    { key: 'theme', icon: dark ? 'sun' : 'night', label: dark ? 'Switch to light' : 'Switch to dark', words: 'theme appearance mode', run: () => { window.osmTheme.toggle(); close(); } },
    ...(spaces.length > 1
      ? [
          space && { key: 'all', icon: 'cards', label: 'Show all Spaces', words: 'space', run: () => { set({ space: null }); close(); } },
          ...spaces.filter((s) => s.space !== space).map((s) => ({ key: `s:${s.space}`, hue: hues[s.space], label: html`Show only <${SpaceName} space=${s.space} />`, words: `space ${s.space}`, plain: `show only ${s.space}`, run: () => { set({ space: s.space }); close(); } })),
        ]
      : []),
  ].filter(Boolean);
}

function Bar({ first }) {
  const [text, setText] = useState(first);
  const [at, setAt] = useState(0);
  const list = useRef(null);
  const { memories, writable } = use((s) => ({ memories: s.memories, writable: canWrite(s) }));
  const query = text.trim();
  const found = useRecall(text, null, { limit: 7 });
  const wanted = useMemo(() => terms(query), [query]);

  const items = useMemo(() => {
    const remembered = (memory, group) => ({ key: memory.id, group, memory, run: () => { close(); openMemory(memory.id); } });
    if (!query) {
      const latest = [...memories].sort((a, b) => b.created_at - a.created_at).slice(0, 3);
      return [...latest.map((m) => remembered(m, 'Latest')), ...commands().map((c) => ({ ...c, group: c.key.startsWith('s:') || c.key === 'all' ? 'Spaces' : 'Do' }))];
    }
    const lower = query.toLowerCase();
    const named = (c) => `${c.plain ?? c.label}`.toLowerCase();
    const doing = commands().filter((c) => named(c).includes(lower) || c.words.split(' ').some((word) => word.startsWith(lower)));
    const asking = [{ key: 'ask', group: 'Ask', icon: 'search', label: html`Ask <q>${query}</q>`, run: () => ask(query) }];
    const known = found.hits.map((hit) => remembered(hit.memory, 'Memories'));
    // What Enter does must not change while the engine is still looking, so only instant matches
    // decide what comes first: a command or a memory called just that, or else the question.
    const command = lower.length > 1 && doing.some((c) => named(c).startsWith(lower) || `${named(c)} ${c.words}`.split(' ').includes(lower));
    const [best] = search(memories, query);
    const title = best && fold(best.title);
    const direct = best && terms(query).every((term) => title.includes(term));
    const list = [doing.slice(0, 4).map((c) => ({ ...c, group: 'Do' })), known, asking];
    const [first, second, third] = command ? list : direct ? [list[1], list[2], list[0]] : [list[2], list[1], list[0]];
    return [
      ...first,
      ...second,
      ...third,
      ...(writable ? [{ key: 'keep', group: 'New', icon: 'plus', label: html`Remember <q>${query}</q>`, keys: 'mod enter', run: () => compose({ text: query }) }] : []),
    ];
  }, [query, found, memories, writable]);

  useEffect(() => setAt(0), [query]);
  useEffect(() => list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }), [at]);

  const current = Math.min(at, items.length - 1);
  const steer = (e) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setAt((current + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length);
    } else if (e.key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      if (modKey(e) && query && writable) compose({ text: query });
      else items[current]?.run();
    }
  };

  let group = null;
  return html`<${Modal} cls="palette" label="Find, ask or do" onClose=${close}>
    <label class="palette-field"><${Icon} name="search" size=${20} />
      <input type="text" dir="auto" autofocus placeholder="Find, ask, or write something down" value=${text} role="combobox"
        aria-expanded="true" aria-controls="palette-list" aria-activedescendant=${`palette-${current}`} autocomplete="off" spellcheck="false"
        onInput=${(e) => setText(e.currentTarget.value)} onKeyDown=${steer} />
      <button type="button" class="palette-esc" onClick=${close}><kbd>Esc</kbd></button>
    </label>
    <div class="palette-list" id="palette-list" role="listbox" ref=${list}>
      ${items.map((item, i) => {
        const heading = item.group !== group && html`<p class="palette-group" role="presentation">${(group = item.group)}</p>`;
        return html`${heading}<button type="button" role="option" id=${`palette-${i}`} key=${item.key} aria-selected=${i === current} tabindex="-1"
            data-hue=${item.memory ? get().hues[item.memory.space] : item.hue} onMouseMove=${() => i !== current && setAt(i)} onClick=${item.run}>
          ${item.memory ? html`<${Moon} strength=${item.memory.strength} size=${16} />` : item.icon ? html`<${Icon} name=${item.icon} />` : html`<span class="dot"></span>`}
          <span class="palette-label" dir="auto">${item.memory ? html`<${Marked} text=${item.memory.title} wanted=${wanted} />` : item.label}</span>
          ${item.memory && html`<small><${SpaceName} space=${item.memory.space} /></small>`}
          ${item.keys && html`<${Keys} keys=${item.keys} />`}
        </button>`;
      })}
    </div>
  <//>`;
}
