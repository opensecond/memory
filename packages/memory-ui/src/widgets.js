// Composable public widgets for @opensecond/memory-ui.
// Every widget works BOTH inside a shared <MemoryProvider> AND standalone with `client`/`baseUrl` props.

import { canWrite, count, questions } from '@opensecond/memory-client';
import { MaybeProvider, MemoryProvider, useMemory, useMemoryStore } from './context.js';
import { Answers, sift, useRecall } from './components/answers.js';
import { Icon, IconButton } from './components/bits.js';
import { MemoryCard as BaseMemoryCard, MemoryRow } from './components/card.js';
import { Composer, ComposerInline } from './components/composer.js';
import { MapCanvas } from './components/map.js';
import { ModelsHealthPanel } from './components/models.js';
import { Palette } from './components/palette.js';
import { Reader } from './components/reader.js';
import { Shell } from './components/shell.js';
import { SpaceSwitcher } from './components/spaces.js';
import { Atlas } from './pages/atlas.js';
import { Gate } from './pages/gate.js';
import { Digests, Memories, Rules } from './pages/memories.js';
import { Changes, Connect, Engine, Room } from './pages/room.js';
import { Asked, Start } from './pages/start.js';
import { html, useMemo, useRef, useState } from './vendor/preact-htm.js';

const PAGES = {
  start: Start,
  memories: Memories,
  rules: Rules,
  digests: Digests,
  map: Atlas,
  connect: Room,
  engine: Room,
  history: Room,
};

function StudioInner({ hideHeader = false, hideSettings = false, enableShortcuts = true }) {
  const { phase, health, page } = useMemory((s) => ({
    phase: s.phase,
    health: s.health,
    page: s.route.page,
  }));
  if (!health || phase === 'locked') return html`<${Gate} />`;
  const Page = PAGES[page] ?? Start;
  return html`<div class=${hideHeader ? 'osm-embedded-studio' : ''}>
    <${Shell} hideHeader=${hideHeader} hideSettings=${hideSettings} enableShortcuts=${enableShortcuts}>
      <${Page} />
    <//>
  </div>`;
}

/**
 * Drop-in full Memory Studio application. Mounts cleanly inside any host route/tab or full-page
 * standalone mode without touching global CSS or `window.location` (unless `routing="hash"`).
 */
export function MemoryStudio({
  store,
  client,
  baseUrl,
  token,
  getToken,
  headers,
  space,
  initialSpace,
  lockedSpace,
  initialPage = 'start',
  routing = 'memory',
  pollIntervalMs = 6_000,
  persist = false,
  storagePrefix = 'osm',
  readonly = false,
  theme = 'auto',
  standalone = false,
  hideHeader = false,
  hideSettings = false,
  enableShortcuts = true,
  className = '',
  style,
  onSelectMemory,
  onSpaceChange,
  onNavigate,
  onUnauthorized,
  onToast,
}) {
  return html`<${MaybeProvider}
    store=${store}
    client=${client}
    baseUrl=${baseUrl}
    token=${token}
    getToken=${getToken}
    headers=${headers}
    space=${space}
    initialSpace=${initialSpace}
    lockedSpace=${lockedSpace}
    initialPage=${initialPage}
    routing=${routing}
    pollIntervalMs=${pollIntervalMs}
    persist=${persist}
    storagePrefix=${storagePrefix}
    readonly=${readonly}
    theme=${theme}
    standalone=${standalone}
    className=${className}
    style=${style}
    onSelectMemory=${onSelectMemory}
    onSpaceChange=${onSpaceChange}
    onNavigate=${onNavigate}
    onUnauthorized=${onUnauthorized}
    onToast=${onToast}
  >
    <${StudioInner} hideHeader=${hideHeader} hideSettings=${hideSettings} enableShortcuts=${enableShortcuts} />
  </${MaybeProvider}>`;
}

function MapInner({ height = 420, space: propSpace, selectedId, glance = false, onSelect, onSelectSpace }) {
  const store = useMemoryStore();
  const { memories, storeSpace, open, scene } = useMemory((s) => ({
    memories: s.memories,
    storeSpace: s.space,
    open: s.route.open,
    scene: s.scene,
  }));
  const chart = useRef(null);
  const activeSpace = propSpace !== undefined ? propSpace : storeSpace;
  const activeSelected = selectedId !== undefined ? selectedId : open;
  const chosen = scene?.byId?.has(activeSelected) ? activeSelected : null;
  const focus = useMemo(
    () =>
      chosen
        ? { key: `one ${chosen}`, ids: [chosen, ...(scene?.neighbours?.get(chosen) ?? [])], closest: 1.5 }
        : { key: `all ${activeSpace ?? ''}` },
    [chosen, activeSpace, scene],
  );
  const cssHeight = typeof height === 'number' ? `${height}px` : height;
  return html`<div class="osm-widget-map" style=${{ height: cssHeight }}>
    <${MapCanvas}
      glance=${glance}
      label=${`Map of ${count(memories.length, 'memory')}`}
      view=${{ space: activeSpace, selected: chosen, insets: { left: 12, right: 12, top: 12, bottom: 12 }, threads: true }}
      focus=${focus}
      onReady=${(c) => { chart.current = c; }}
      onPick=${(id) => {
        if (!id) return;
        if (onSelect) onSelect(store.get().byId.get(id) ?? { id });
        else store.openMemory(id);
      }}
      onLand=${(land) => {
        if (onSelectSpace) onSelectSpace(land);
        else store.set({ space: land === activeSpace ? null : land });
      }}
    />
    ${!glance && html`<div class="atlas-zoom" style=${{ right: '12px', bottom: '12px', position: 'absolute' }}>
      <${IconButton} name="plus" label="Zoom in" onClick=${() => chart.current?.zoomBy(1.35)} />
      <${IconButton} name="minus" label="Zoom out" onClick=${() => chart.current?.zoomBy(1 / 1.35)} />
      <${IconButton} name="fit" label="Show everything" onClick=${() => chart.current?.frame({ space: activeSpace })} />
    </div>`}
  </div>`;
}

/** Composable interactive Living Map widget. */
export function MemoryMap({
  store, client, baseUrl, token, getToken, headers, theme, className, style,
  height = 420, space, selectedId, glance = false, onSelect, onSelectSpace,
}) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} getToken=${getToken} headers=${headers} space=${space} theme=${theme} className=${className} style=${style}>
    <${MapInner} height=${height} space=${space} selectedId=${selectedId} glance=${glance} onSelect=${onSelect} onSelectSpace=${onSelectSpace} />
  </${MaybeProvider}>`;
}

function AskInner({ space: propSpace, placeholder = 'Ask your memory anything…', limit = 8, onSelectHit, autoFocus = false }) {
  const storeSpace = useMemory((s) => s.space);
  const activeSpace = propSpace !== undefined ? propSpace : storeSpace;
  const [text, setText] = useState('');
  const [all, setAll] = useState(false);
  const found = useRecall(text, activeSpace, { limit });
  const asking = text.trim().length > 1;
  const { first, rest, vague } = useMemo(() => sift(found.hits), [found]);
  const answers = useMemo(() => (all ? [...first, ...rest] : first), [all, first, rest]);
  return html`<div class="osm-widget-ask">
    <form class="ask" role="search" data-busy=${found.busy} onSubmit=${(e) => e.preventDefault()}>
      <span class="ask-moon"><${Icon} name="search" size=${20} /></span>
      <input
        type="text"
        dir="auto"
        autofocus=${autoFocus}
        value=${text}
        placeholder=${placeholder}
        aria-label=${placeholder}
        autocomplete="off"
        onInput=${(e) => { setText(e.currentTarget.value); setAll(false); }}
      />
      ${asking && html`<${IconButton} name="close" label="Clear" onClick=${() => setText('')} />`}
    </form>
    ${asking && html`<${Answers}
      found=${found}
      hits=${answers}
      vague=${vague}
      rest=${all ? 0 : rest.length}
      onMore=${() => setAll(true)}
      text=${text}
      onSelect=${onSelectHit}
    />`}
  </div>`;
}

/** Composable Ask-first instant lexical + live semantic/graph recall widget. */
export function MemoryAsk({
  store, client, baseUrl, token, getToken, headers, theme, className, style,
  space, placeholder, limit = 8, onSelectHit, autoFocus = false,
}) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} getToken=${getToken} headers=${headers} space=${space} theme=${theme} className=${className} style=${style}>
    <${AskInner} space=${space} placeholder=${placeholder} limit=${limit} onSelectHit=${onSelectHit} autoFocus=${autoFocus} />
  </${MaybeProvider}>`;
}

/** Composable filterable Memory Cards grid widget. */
export function MemoryList({ store, client, baseUrl, token, getToken, headers, space, theme, className, style, hideTabs = true, onSelect }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} getToken=${getToken} headers=${headers} space=${space} theme=${theme} className=${className} style=${style}>
    <${Memories} hideTabs=${hideTabs} onSelect=${onSelect} />
  </${MaybeProvider}>`;
}

/** Single memory card widget. */
export function MemoryCard({ store, client, baseUrl, token, theme, className, style, memory, wanted, showShelf = true, onSelect }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <${BaseMemoryCard} memory=${memory} wanted=${wanted} showShelf=${showShelf} onSelect=${onSelect} />
  </${MaybeProvider}>`;
}

/** Composable slide-out or inline Memory Reader widget. */
export function MemoryReader({ store, client, baseUrl, token, theme, className, style, memoryId, inline = false, onClose }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <${Reader} memoryId=${memoryId} inline=${inline} onClose=${onClose} />
  </${MaybeProvider}>`;
}

/** Composable inline or modal Remember / Rule Composer widget. */
export function MemoryComposer({ store, client, baseUrl, token, theme, className, style, inline = true, defaultSpace, initialText = '', initialKind = 'memory', onSaved, onClose }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    ${inline
      ? html`<${ComposerInline} defaultSpace=${defaultSpace} initialText=${initialText} initialKind=${initialKind} onSaved=${onSaved} onClose=${onClose} />`
      : html`<${Composer} />`}
  </${MaybeProvider}>`;
}

function AttentionInner() {
  const list = useMemory(questions);
  if (!list.length) return html`<div class="osm-widget-panel"><p class="lead">Everything looks clear — no conflicts, trial rules, or fading memories waiting.</p></div>`;
  return html`<div class="osm-widget-panel"><${Asked} list=${list} /></div>`;
}

/** Composable Attention Inbox (conflicts, trial rules, fading FSRS-5 memories). */
export function MemoryAttention({ store, client, baseUrl, token, space, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} space=${space} theme=${theme} className=${className} style=${style}>
    <${AttentionInner} />
  </${MaybeProvider}>`;
}

/** Composable L1/L2 Digests widget. */
export function MemoryDigests({ store, client, baseUrl, token, space, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} space=${space} theme=${theme} className=${className} style=${style}>
    <${Digests} hideTabs=${true} />
  </${MaybeProvider}>`;
}

/** Composable Standing & Trial Rules widget. */
export function MemoryRules({ store, client, baseUrl, token, space, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} space=${space} theme=${theme} className=${className} style=${style}>
    <${Rules} hideTabs=${true} />
  </${MaybeProvider}>`;
}

/** Composable Plug-and-Play Pipeline Engine control panel (`On | Watch | Off`). */
export function MemoryEnginePanel({ store, client, baseUrl, token, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <div class="osm-widget-panel"><${Engine} /></div>
  </${MaybeProvider}>`;
}

/** Composable live Model Health checklist for all required local models. */
export function MemoryModelsPanel({ store, client, baseUrl, token, theme, className, style, compact = false, title = 'Required models' }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <div class="osm-widget-panel"><${ModelsHealthPanel} compact=${compact} title=${title} /></div>
  </${MaybeProvider}>`;
}

/** Composable Client MCP Setup snippet panel. */
export function MemoryConnectPanel({ store, client, baseUrl, token, theme, className, style, plain = false }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <div class="osm-widget-panel"><${Connect} plain=${plain} /></div>
  </${MaybeProvider}>`;
}

/** Composable Belief Revision Audit History timeline. */
export function MemoryHistoryPanel({ store, client, baseUrl, token, space, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} space=${space} theme=${theme} className=${className} style=${style}>
    <div class="osm-widget-panel"><${Changes} /></div>
  </${MaybeProvider}>`;
}

/** Composable Space Switcher dropdown. */
export function MemorySpaceSwitcher({ store, client, baseUrl, token, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <${SpaceSwitcher} />
  </${MaybeProvider}>`;
}

/** Composable Command Palette (`⌘K`). */
export function MemoryCommandPalette({ store, client, baseUrl, token, theme, className, style }) {
  return html`<${MaybeProvider} store=${store} client=${client} baseUrl=${baseUrl} token=${token} theme=${theme} className=${className} style=${style}>
    <${Palette} />
  </${MaybeProvider}>`;
}

export { MemoryRow, canWrite };
