// The frame around every page: the bar on top, the tabs on a phone, and everything that floats.

import { html, useEffect } from '../../vendor/preact-htm.js';
import { canWrite, dismiss, get, linkTo, load, set, use } from '../state.js';
import { Icon, IconButton, Keys, Mark, modKey } from './bits.js';
import { compose, Composer } from './composer.js';
import { openPalette, Palette } from './palette.js';
import { Reader } from './reader.js';
import { SpaceSwitcher } from './spaces.js';

const TABS = [
  { page: 'start', icon: 'home', label: 'Home' },
  { page: 'memories', icon: 'cards', label: 'Memories', also: ['rules', 'digests'] },
  { page: 'map', icon: 'map', label: 'Map' },
];
const SETUP = ['connect', 'engine', 'history'];

const goHome = () => set({ ask: '' });

export function Shell({ children }) {
  const { route, writable, offline } = use((s) => ({ route: s.route, writable: canWrite(s), offline: s.phase === 'offline' }));
  useShortcuts();
  useEffect(() => scrollTo(0, 0), [route.page]);
  const current = (tab) => (tab.page === route.page || tab.also?.includes(route.page) ? 'page' : undefined);
  return html`
    <header class="bar">
      <a class="brand" href=${linkTo('start')} onClick=${goHome} aria-label="OpenSecond Memory, home"><${Mark} /><b>OpenSecond Memory</b></a>
      <${SpaceSwitcher} />
      <nav class="seg" aria-label="Pages">${TABS.map((tab) => html`
        <a href=${linkTo(tab.page)} aria-current=${current(tab)} onClick=${tab.page === 'start' ? goHome : undefined}>${tab.label}</a>`)}</nav>
      <div class="bar-end">
        <button type="button" class="find" onClick=${() => openPalette()} aria-label="Find, ask or do"><${Icon} name="search" size=${17} /><span>Find or ask</span><${Keys} keys="mod K" /></button>
        ${writable && html`<button type="button" class="btn remember" onClick=${() => compose()}><${Icon} name="plus" size=${17} /><span>Remember</span></button>`}
        <${ThemeButton} />
        <a class="icon-btn" href=${linkTo('connect')} aria-label="Settings" title="Settings" aria-current=${SETUP.includes(route.page) ? 'page' : undefined}><${Icon} name="sliders" /></a>
      </div>
    </header>
    ${offline && html`<div class="offline" role="alert"><span class="dot"></span>The memory service stopped answering. This page reconnects by itself.<button type="button" class="btn line small" onClick=${load}>Try now</button></div>`}
    ${children}
    <nav class="tabs" aria-label="Pages">
      ${TABS.slice(0, 2).map((tab) => html`<${Tab} ...${tab} current=${current(tab)} />`)}
      ${writable && html`<button type="button" class="tab-new" aria-label="Remember something" onClick=${() => compose()}><${Icon} name="plus" size=${22} /></button>`}
      <${Tab} ...${TABS[2]} current=${current(TABS[2])} />
      <${Tab} page="connect" icon="sliders" label="Settings" current=${SETUP.includes(route.page) ? 'page' : undefined} />
    </nav>
    <${Reader} />
    <${Palette} />
    <${Composer} />
    <${Toasts} />`;
}

const Tab = ({ page, icon, label, current }) => html`
  <a href=${linkTo(page)} aria-current=${current} onClick=${page === 'start' ? goHome : undefined}><${Icon} name=${icon} size=${22} />${label}</a>`;

function ThemeButton() {
  use((s) => s.theme);
  const dark = document.documentElement.dataset.theme === 'dark';
  return html`<${IconButton} name=${dark ? 'sun' : 'night'} label=${dark ? 'Switch to light' : 'Switch to dark'} onClick=${() => window.osmTheme.toggle()} />`;
}

function useShortcuts() {
  useEffect(() => {
    const press = (e) => {
      if (modKey(e) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        if (get().palette) set({ palette: null });
        else openPalette();
        return;
      }
      const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) || document.querySelector('dialog[open]');
      if (typing || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === '/') {
        e.preventDefault();
        openPalette();
      } else if (e.key === 'c' && canWrite(get())) {
        e.preventDefault();
        compose();
      }
    };
    document.addEventListener('keydown', press);
    return () => document.removeEventListener('keydown', press);
  }, []);
}

function Toasts() {
  const toasts = use((s) => s.toasts);
  return html`<div class="toasts" role="status" aria-live="polite">${toasts.map((t) => html`
    <div class="toast" key=${t.id} data-tone=${t.tone}>
      <span>${t.text}${t.quote && html` <q dir="auto">${t.quote}</q>`}</span>
      ${t.action && html`<button type="button" onClick=${() => { dismiss(t.id); t.run(); }}>${t.action}</button>`}
      <${IconButton} name="close" size=${14} label="Dismiss" onClick=${() => dismiss(t.id)} />
    </div>`)}</div>`;
}
