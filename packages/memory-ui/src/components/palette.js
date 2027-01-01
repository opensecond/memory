// The bar behind Command K: find a memory, ask, write something down, or go somewhere.

import { canWrite, isMemoryEnabled } from '@opensecond/memory-client';
import { fold, search, terms } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useMemo, useRef, useState } from '../vendor/preact-htm.js';
import { useRecall } from './answers.js';
import { Icon, Keys, Modal, modKey, Moon, SpaceName } from './bits.js';
import { Marked } from './prose.js';

export function Palette() {
  const palette = useMemory((s) => s.palette);
  return palette && html`<${Bar} first=${palette.text} />`;
}

function buildCommands(store) {
  const s = store.get();
  const { spaces, space, hues, lockedSpace } = s;
  const close = () => store.set({ palette: null });
  const visit = (page) => () => {
    close();
    store.go(page);
  };
  const dark = store.getTheme ? store.getTheme() === 'dark' : document.documentElement.dataset.theme === 'dark';
  return [
    canWrite(s) && { key: 'new', icon: 'plus', label: 'Remember something', words: 'new add write capture note', run: () => store.compose() },
    canWrite(s) && { key: 'rule', icon: 'check', label: 'Add a rule for your apps', words: 'lesson always never', run: () => store.compose({ kind: 'rule' }) },
    canWrite(s) && {
      key: 'switch',
      icon: 'lock',
      label: isMemoryEnabled(s) ? 'Switch memory off for all apps' : 'Switch memory on for all apps',
      words: 'pause stop resume toggle off on privacy apps',
      run: () => { close(); store.actions.setMemoryEnabled(!isMemoryEnabled(s)); },
    },
    { key: 'home', icon: 'home', label: 'Home', words: 'start ask', run: () => { store.set({ ask: '' }); visit('start')(); } },
    { key: 'memories', icon: 'cards', label: 'Memories', words: 'all list browse', run: visit('memories') },
    { key: 'map', icon: 'map', label: 'Map', words: 'graph constellation links', run: visit('map') },
    { key: 'connect', icon: 'plug', label: 'Connect an app', words: 'mcp setup claude codex cursor t3 zed install', run: visit('connect') },
    { key: 'engine', icon: 'engine', label: 'How it thinks', words: 'engine modules pipeline shadow stages settings', run: visit('engine') },
    { key: 'history', icon: 'clock', label: 'What changed', words: 'history revisions timeline log', run: visit('history') },
    { key: 'theme', icon: dark ? 'sun' : 'night', label: dark ? 'Switch to light' : 'Switch to dark', words: 'theme appearance mode', run: () => { store.toggleTheme?.(); close(); } },
    ...(!lockedSpace && spaces.length > 1
      ? [
          space && { key: 'all', icon: 'cards', label: 'Show all Spaces', words: 'space', run: () => { store.set({ space: null }); close(); } },
          ...spaces.filter((sp) => sp.space !== space).map((sp) => ({
            key: `s:${sp.space}`,
            hue: hues[sp.space],
            label: html`Show only <${SpaceName} space=${sp.space} />`,
            words: `space ${sp.space}`,
            plain: `show only ${sp.space}`,
            run: () => { store.set({ space: sp.space }); close(); },
          })),
        ]
      : []),
  ].filter(Boolean);
}

function Bar({ first }) {
  const store = useMemoryStore();
  const close = () => store.set({ palette: null });
  const [text, setText] = useState(first);
  const [at, setAt] = useState(0);
  const list = useRef(null);
  const { memories, writable, hues } = useMemory((s) => ({
    memories: s.memories,
    writable: canWrite(s),
    hues: s.hues,
  }));
  const query = text.trim();
  const found = useRecall(text, null, { limit: 7 });
  const wanted = useMemo(() => terms(query), [query]);

  const items = useMemo(() => {
    const cmds = buildCommands(store);
    const remembered = (memory, group) => ({ key: memory.id, group, memory, run: () => { close(); store.openMemory(memory.id); } });
    if (!query) {
      const latest = [...memories].sort((a, b) => b.created_at - a.created_at).slice(0, 3);
      return [...latest.map((m) => remembered(m, 'Latest')), ...cmds.map((c) => ({ ...c, group: c.key.startsWith('s:') || c.key === 'all' ? 'Spaces' : 'Do' }))];
    }
    const lower = query.toLowerCase();
    const namedCmd = (c) => `${c.plain ?? c.label}`.toLowerCase();
    const doing = cmds.filter((c) => namedCmd(c).includes(lower) || c.words.split(' ').some((word) => word.startsWith(lower)));
    const asking = [{ key: 'ask', group: 'Ask', icon: 'search', label: html`Ask <q>${query}</q>`, run: () => store.ask(query) }];
    const known = found.hits.map((hit) => remembered(hit.memory, 'Memories'));
    const command = lower.length > 1 && doing.some((c) => namedCmd(c).startsWith(lower) || `${namedCmd(c)} ${c.words}`.split(' ').includes(lower));
    const [best] = search(memories, query);
    const title = best && fold(best.title);
    const direct = best && terms(query).every((term) => title.includes(term));
    const buckets = [doing.slice(0, 4).map((c) => ({ ...c, group: 'Do' })), known, asking];
    const [p1, p2, p3] = command ? buckets : direct ? [buckets[1], buckets[2], buckets[0]] : [buckets[2], buckets[1], buckets[0]];
    return [
      ...p1,
      ...p2,
      ...p3,
      ...(writable ? [{ key: 'keep', group: 'New', icon: 'plus', label: html`Remember <q>${query}</q>`, keys: 'mod enter', run: () => store.compose({ text: query }) }] : []),
    ];
  }, [store, query, found, memories, writable]);

  useEffect(() => setAt(0), [query]);
  useEffect(() => list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }), [at]);

  const current = Math.min(at, Math.max(0, items.length - 1));
  const steer = (e) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setAt((current + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length);
    } else if (e.key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      if (modKey(e) && query && writable) store.compose({ text: query });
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
            data-hue=${item.memory ? hues[item.memory.space] : item.hue} onMouseMove=${() => i !== current && setAt(i)} onClick=${item.run}>
          ${item.memory ? html`<${Moon} strength=${item.memory.strength} size=${16} />` : item.icon ? html`<${Icon} name=${item.icon} />` : html`<span class="dot"></span>`}
          <span class="palette-label" dir="auto">${item.memory ? html`<${Marked} text=${item.memory.title} wanted=${wanted} />` : item.label}</span>
          ${item.memory && html`<small><${SpaceName} space=${item.memory.space} /></small>`}
          ${item.keys && html`<${Keys} keys=${item.keys} />`}
        </button>`;
      })}
    </div>
  <//>`;
}
