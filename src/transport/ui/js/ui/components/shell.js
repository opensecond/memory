// The frame around MemoryStudio: top bar, phone tabs, and floating Reader/Palette/Composer/Toasts.

import { canWrite } from '../../client/index.js';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect } from '../../../vendor/preact-htm.js';
import { Icon, IconButton, Keys, Mark, modKey } from './bits.js';
import { Composer } from './composer.js';
import { ModelsPill } from './models.js';
import { Palette } from './palette.js';
import { Reader } from './reader.js';
import { SpaceSwitcher } from './spaces.js';

const TABS = [
  { page: 'start', icon: 'home', label: 'Home' },
  { page: 'memories', icon: 'cards', label: 'Memories', also: ['rules', 'digests'] },
  { page: 'map', icon: 'map', label: 'Map' },
];
const SETUP = ['connect', 'engine', 'history'];

export function Shell({ hideHeader = false, hideSettings = false, enableShortcuts = true, children }) {
  const store = useMemoryStore();
  const { route, writable, offline } = useMemory((s) => ({
    route: s.route,
    writable: canWrite(s),
    offline: s.phase === 'offline',
  }));
  useShortcuts(store, enableShortcuts);
  useEffect(() => {
    if (store.routing === 'hash') scrollTo(0, 0);
  }, [store, route.page]);

  const navClick = (page) => (e) => {
    if (page === 'start') store.set({ ask: '' });
    if (store.routing !== 'hash') {
      e.preventDefault();
      store.go(page);
    }
  };
  const current = (tab) => (tab.page === route.page || tab.also?.includes(route.page) ? 'page' : undefined);

  return html`
    ${!hideHeader && html`<header class="bar">
      <a class="brand" href=${store.linkTo('start')} onClick=${navClick('start')} aria-label="OpenSecond Memory, home"><${Mark} /><b>OpenSecond Memory</b></a>
      <${SpaceSwitcher} />
      <nav class="seg" aria-label="Pages">${TABS.map((tab) => html`
        <a href=${store.linkTo(tab.page)} aria-current=${current(tab)} onClick=${navClick(tab.page)}>${tab.label}</a>`)}</nav>
      <div class="bar-end">
        <${ModelsPill} onClick=${navClick('engine')} />
        <button type="button" class="find" onClick=${() => store.openPalette()} aria-label="Find, ask or do"><${Icon} name="search" size=${17} /><span>Find or ask</span><${Keys} keys="mod K" /></button>
        ${writable && html`<button type="button" class="btn remember" onClick=${() => store.compose()}><${Icon} name="plus" size=${17} /><span>Remember</span></button>`}
        <${ThemeButton} />
        ${!hideSettings && html`<a class="icon-btn" href=${store.linkTo('connect')} onClick=${navClick('connect')} aria-label="Settings" title="Settings" aria-current=${SETUP.includes(route.page) ? 'page' : undefined}><${Icon} name="sliders" /></a>`}
      </div>
    </header>`}
    ${offline && html`<div class="offline" role="alert"><span class="dot"></span>The memory service stopped answering. This page reconnects by itself.<button type="button" class="btn line small" onClick=${() => store.load()}>Try now</button></div>`}
    ${children}
    ${!hideHeader && html`<nav class="tabs" aria-label="Pages">
      ${TABS.slice(0, 2).map((tab) => html`<${Tab} ...${tab} href=${store.linkTo(tab.page)} onClick=${navClick(tab.page)} current=${current(tab)} />`)}
      ${writable && html`<button type="button" class="tab-new" aria-label="Remember something" onClick=${() => store.compose()}><${Icon} name="plus" size=${22} /></button>`}
      <${Tab} ...${TABS[2]} href=${store.linkTo(TABS[2].page)} onClick=${navClick(TABS[2].page)} current=${current(TABS[2])} />
      ${!hideSettings && html`<${Tab} page="connect" icon="sliders" label="Settings" href=${store.linkTo('connect')} onClick=${navClick('connect')} current=${SETUP.includes(route.page) ? 'page' : undefined} />`}
    </nav>`}
    <${Reader} />
    <${Palette} />
    <${Composer} />
    <${Toasts} />`;
}

const Tab = ({ icon, label, href, onClick, current }) => html`
  <a href=${href} aria-current=${current} onClick=${onClick}><${Icon} name=${icon} size=${22} />${label}</a>`;

function ThemeButton() {
  const store = useMemoryStore();
  useMemory((s) => s.theme);
  const dark = store.getTheme ? store.getTheme() === 'dark' : document.documentElement.dataset.theme === 'dark';
  return html`<${IconButton} name=${dark ? 'sun' : 'night'} label=${dark ? 'Switch to light' : 'Switch to dark'} onClick=${() => store.toggleTheme?.()} />`;
}

function useShortcuts(store, enabled) {
  useEffect(() => {
    if (!enabled) return undefined;
    const press = (e) => {
      if (modKey(e) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        if (store.get().palette) store.set({ palette: null });
        else store.openPalette();
        return;
      }
      const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) || document.querySelector('dialog[open]');
      if (typing || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === '/') {
        e.preventDefault();
        store.openPalette();
      } else if (e.key === 'c' && canWrite(store.get())) {
        e.preventDefault();
        store.compose();
      }
    };
    document.addEventListener('keydown', press);
    return () => document.removeEventListener('keydown', press);
  }, [store, enabled]);
}

export function Toasts() {
  const store = useMemoryStore();
  const toasts = useMemory((s) => s.toasts);
  return html`<div class="toasts" role="status" aria-live="polite">${toasts.map((t) => html`
    <div class="toast" key=${t.id} data-tone=${t.tone}>
      <span>${t.text}${t.quote && html` <q dir="auto">${t.quote}</q>`}</span>
      ${t.action && html`<button type="button" onClick=${() => { store.dismiss(t.id); t.run(); }}>${t.action}</button>`}
      <${IconButton} name="close" size=${14} label="Dismiss" onClick=${() => store.dismiss(t.id)} />
    </div>`)}</div>`;
}
