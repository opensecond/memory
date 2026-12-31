// Small parts shared by every page.

import { html, useEffect, useLayoutEffect, useRef, useState } from '../vendor/preact-htm.js';
import { spaceParts } from '@opensecond/memory-client/lib';
import { ago, fullDate } from '@opensecond/memory-client/lib';
import { moonPhase } from '@opensecond/memory-client/map';
import { useMemory } from '../context.js';

const PATHS = {
  home: 'M3.6 9 10 3.7 16.4 9v6.4a1.1 1.1 0 0 1-1.1 1.1h-3.2v-4.2H7.9v4.2H4.7a1.1 1.1 0 0 1-1.1-1.1z',
  cards: 'M4.9 3.9h10.2a1.4 1.4 0 0 1 1.4 1.4v3.4a1.4 1.4 0 0 1-1.4 1.4H4.9a1.4 1.4 0 0 1-1.4-1.4V5.3a1.4 1.4 0 0 1 1.4-1.4zM3.5 13.1h13M3.5 16.1h7.6',
  map: 'M10.1 3.2c3.9 0 6.8 2.4 6.8 6.4s-2.9 7.2-7 7.2-6.8-2.8-6.8-6.6 3.1-7 7-7zM10.3 6.7c2 0 3.3 1.2 3.3 3.1s-1.4 3.5-3.4 3.5-3.4-1.3-3.4-3.2 1.5-3.4 3.5-3.4z',
  plus: 'M10 4.4v11.2M4.4 10h11.2',
  minus: 'M4.4 10h11.2',
  search: 'M9 3.7a5.3 5.3 0 1 1 0 10.6A5.3 5.3 0 0 1 9 3.7zM12.9 12.9l3.6 3.6',
  sun: 'M10 6.8a3.2 3.2 0 1 1 0 6.4 3.2 3.2 0 0 1 0-6.4zM10 2.6v1.3M10 16.1v1.3M2.6 10h1.3M16.1 10h1.3M4.8 4.8l.9.9M14.3 14.3l.9.9M4.8 15.2l.9-.9M14.3 5.7l.9-.9',
  night: 'M16.3 11.7A6.8 6.8 0 0 1 8.3 3.7a6.8 6.8 0 1 0 8 8z',
  sliders: 'M3.4 6.3h7M14.7 6.3h1.9M3.4 13.7h1.9M9.6 13.7h7M12.6 4.2a2.1 2.1 0 1 1 0 4.2 2.1 2.1 0 0 1 0-4.2zM7.4 11.6a2.1 2.1 0 1 1 0 4.2 2.1 2.1 0 0 1 0-4.2z',
  pin: 'M7.1 3.5h5.8M8 3.5v4.7l-2.3 3.1h8.6L12 8.2V3.5M10 11.3v5.2',
  copy: 'M8.6 7.3h6.5a1.4 1.4 0 0 1 1.4 1.4v6.4a1.4 1.4 0 0 1-1.4 1.4H8.6a1.4 1.4 0 0 1-1.4-1.4V8.7a1.4 1.4 0 0 1 1.4-1.4zM12.8 7.1V5a1.4 1.4 0 0 0-1.4-1.4H5A1.4 1.4 0 0 0 3.6 5v6.3a1.4 1.4 0 0 0 1.4 1.4h2',
  edit: 'M11.9 5.1l3 3M4 16l.7-3.3 8.4-8.4a1.5 1.5 0 0 1 2.1 0l.5.5a1.5 1.5 0 0 1 0 2.1l-8.4 8.4z',
  bin: 'M4.1 5.9h11.8M8 5.9V4.6a1.1 1.1 0 0 1 1.1-1.1h1.8A1.1 1.1 0 0 1 12 4.6v1.3M5.6 5.9l.6 9.3a1.4 1.4 0 0 0 1.4 1.3h4.8a1.4 1.4 0 0 0 1.4-1.3l.6-9.3',
  link: 'M8.5 11.5a3 3 0 0 0 4.3 0l2.6-2.6a3 3 0 0 0-4.3-4.3l-.9.9M11.5 8.5a3 3 0 0 0-4.3 0l-2.6 2.6a3 3 0 0 0 4.3 4.3l.9-.9',
  close: 'M5.4 5.4l9.2 9.2M14.6 5.4l-9.2 9.2',
  down: 'M6 8.1l4 4 4-4',
  right: 'M8.1 6l4 4-4 4',
  back: 'M11.9 4.9 6.8 10l5.1 5.1',
  arrow: 'M4.4 10h11M10.9 5.5l4.5 4.5-4.5 4.5',
  up: 'M10 15.6V4.6M5.5 9.1 10 4.6l4.5 4.5',
  check: 'M4.6 10.6l3.6 3.6 7.2-8.1',
  clock: 'M10 3.2a6.8 6.8 0 1 1 0 13.6 6.8 6.8 0 0 1 0-13.6zM10 6.3V10l2.5 1.7',
  plug: 'M7.3 3.2v3.5M12.7 3.2v3.5M5.1 6.7h9.8v2.5a4.9 4.9 0 0 1-9.8 0zM10 14.1v2.7',
  engine: 'M10 7.6a2.4 2.4 0 1 1 0 4.8 2.4 2.4 0 0 1 0-4.8zM10 3v2.2M10 14.8V17M3 10h2.2M14.8 10H17M5.1 5.1l1.5 1.5M13.4 13.4l1.5 1.5M5.1 14.9l1.5-1.5M13.4 6.6l1.5-1.5',
  fit: 'M3.6 7.3V5A1.4 1.4 0 0 1 5 3.6h2.3M12.7 3.6H15A1.4 1.4 0 0 1 16.4 5v2.3M16.4 12.7V15a1.4 1.4 0 0 1-1.4 1.4h-2.3M7.3 16.4H5A1.4 1.4 0 0 1 3.6 15v-2.3',
  lock: 'M5.6 8.9h8.8a1.2 1.2 0 0 1 1.2 1.2v5.2a1.2 1.2 0 0 1-1.2 1.2H5.6a1.2 1.2 0 0 1-1.2-1.2v-5.2a1.2 1.2 0 0 1 1.2-1.2zM6.9 8.9V6.6a3.1 3.1 0 0 1 6.2 0v2.3',
  enter: 'M15.4 5.2v3.6a2.2 2.2 0 0 1-2.2 2.2H4.8M8 7.8 4.8 11 8 14.2',
  command: 'M7.2 7.2H5.4a1.8 1.8 0 1 1 1.8-1.8zM7.2 7.2h5.6v5.6H7.2zM12.8 7.2V5.4a1.8 1.8 0 1 1 1.8 1.8zM12.8 12.8h1.8a1.8 1.8 0 1 1-1.8 1.8zM7.2 12.8v1.8a1.8 1.8 0 1 1-1.8-1.8z',
  scale: 'M10 3.6v12.8M6.4 16.4h7.2M4.2 5.8h11.6M4.2 5.8 2.4 10.4a2 2 0 0 0 3.6 0zM15.8 5.8 14 10.4a2 2 0 0 0 3.6 0z',
};

export const Icon = ({ name, size = 18 }) => html`
  <svg class="icon" width=${size} height=${size} viewBox="0 0 20 20" fill="none" stroke="currentColor"
    stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d=${PATHS[name]} /></svg>`;

export const IconButton = ({ name, label, size, cls = '', ...rest }) => html`
  <button type="button" class=${`icon-btn ${cls}`} aria-label=${label} title=${label} ...${rest}><${Icon} name=${name} size=${size} /></button>`;

/** The product's mark: a moon that is nearly full. */
export const Mark = ({ size = 22 }) => html`
  <svg width=${size} height=${size} viewBox="0 0 24 24" aria-hidden="true">
    <circle cx="12" cy="12" r="10.5" fill="#ffb84d" opacity=".34" />
    <path d="M12 1.5a10.5 10.5 0 0 1 0 21 5.2 10.5 0 0 1 0-21z" fill="#ffb84d" />
  </svg>`;

/** How strong a memory is, as a moon in its Space's colour. */
export function Moon({ strength, size = 14 }) {
  const phase = moonPhase(strength);
  const lit =
    phase > 0.97
      ? html`<circle cx="10" cy="10" r="9" fill="var(--hue)" />`
      : html`<path fill="var(--hue)" d=${`M10 1a9 9 0 0 1 0 18A${(9 * Math.abs(Math.cos(Math.PI * phase))).toFixed(2)} 9 0 0 ${phase < 0.5 ? 0 : 1} 10 1z`} />`;
  return html`<svg class="moon" width=${size} height=${size} viewBox="0 0 20 20" aria-hidden="true">
    <circle cx="10" cy="10" r="9" class="moon-shade" />${lit}
  </svg>`;
}

/** Strength in words, so the moon never has to be decoded. */
export function clarity(strength) {
  if (strength === null || strength === undefined || strength >= 0.9) return 'Fresh';
  if (strength >= 0.75) return 'Clear';
  if (strength >= 0.6) return 'Getting faint';
  return 'Fading';
}

export function SpaceName({ space }) {
  const { prefix, name } = spaceParts(space);
  return html`<span class="space-name" dir="auto">${prefix && html`<i>${prefix}</i>`}${name}</span>`;
}

export function SpaceTag({ space }) {
  const hue = useMemory((s) => s.hues[space]);
  return html`<span class="space-tag" data-hue=${hue}><span class="dot"></span><${SpaceName} space=${space} /></span>`;
}

/** A quiet number beside a name. */
export const Count = ({ n }) => html`<small>${n.toLocaleString('en')}</small>`;

export const When = ({ at, text }) => html`<time dateTime=${new Date(at * 1000).toISOString()} title=${fullDate(at)}>${text ?? ago(at)}</time>`;

const MAC = /mac|iphone|ipad/i.test(navigator.userAgentData?.platform ?? navigator.platform ?? '');

/** Keyboard hint. `mod` is the Command key on Apple devices and Ctrl elsewhere. */
export const Keys = ({ keys }) => html`<span class="keys" aria-hidden="true">${keys.split(' ').map((key) =>
  key === 'mod' ? html`<kbd>${MAC ? html`<${Icon} name="command" size=${12} />` : 'Ctrl'}</kbd>`
  : key === 'enter' ? html`<kbd><${Icon} name="enter" size=${13} /></kbd>`
  : html`<kbd>${key}</kbd>`)}</span>`;

export const modKey = (e) => (MAC ? e.metaKey : e.ctrlKey);

/** A button that opens a small list. Children get `close` and return the list's content. */
export function Menu({ label, trigger, children, cls = '', triggerCls = '', align = 'start', disabled = false }) {
  const [open, setOpen] = useState(false);
  const box = useRef(null);
  const close = () => {
    setOpen(false);
    box.current?.querySelector('button')?.focus();
  };
  useEffect(() => {
    if (!open) return undefined;
    const away = (e) => box.current.contains(e.target) || setOpen(false);
    document.addEventListener('pointerdown', away, true);
    const list = box.current.querySelector('.menu');
    (list.querySelector('input') ?? list.querySelector('[aria-checked="true"]') ?? list.querySelector('button'))?.focus();
    return () => document.removeEventListener('pointerdown', away, true);
  }, [open]);
  const steer = (e) => {
    if (!open) return;
    if (e.key === 'Escape') {
      e.stopPropagation();
      e.preventDefault();
      close();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const items = [...box.current.querySelectorAll('.menu button, .menu input')];
      const at = items.indexOf(document.activeElement);
      items[(at + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length]?.focus();
    }
  };
  return html`<span class=${`menu-box ${cls}`} ref=${box} onKeyDown=${steer}>
    <button type="button" class=${triggerCls} aria-haspopup="true" aria-expanded=${open} aria-label=${label} title=${label} disabled=${disabled}
      onClick=${() => setOpen(!open)}>${trigger}</button>
    ${open && html`<div class="menu" data-align=${align} role="menu">${children(close)}</div>`}
  </span>`;
}

export const MenuItem = ({ on = null, children, ...rest }) => html`
  <button type="button" role=${on === null ? 'menuitem' : 'menuitemradio'} aria-checked=${on === null ? undefined : on} ...${rest}>
    ${children}${on && html`<span class="tick"><${Icon} name="check" size=${15} /></span>`}
  </button>`;

/** A dialog above everything else. The browser keeps focus inside and closes it on Escape. */
export function Modal({ cls = '', label, onClose, children }) {
  const box = useRef(null);
  useLayoutEffect(() => {
    const dialog = box.current;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return html`<dialog ref=${box} class=${`modal ${cls}`} aria-label=${label}
    onCancel=${(e) => { e.preventDefault(); onClose(); }}
    onPointerDown=${(e) => e.target === box.current && onClose()}>${children}</dialog>`;
}

/** Three small bars, like the ones for reception. */
export const Bars = ({ level }) => html`<span class="bars" data-level=${level} aria-hidden="true"><i></i><i></i><i></i></span>`;

/** Grows a textarea with its text. */
export function useGrow(ref, text) {
  useLayoutEffect(() => {
    const field = ref.current;
    if (!field) return;
    field.style.height = 'auto';
    field.style.height = `${field.scrollHeight}px`;
  }, [text]);
}

/** True once, when the element first comes near the screen. */
export function useSeen(ref, margin = '300px') {
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const watcher = new IntersectionObserver(([entry]) => entry.isIntersecting && setSeen(true), { rootMargin: margin });
    watcher.observe(ref.current);
    return () => watcher.disconnect();
  }, []);
  return seen;
}

/** Follows a media query such as `(max-width: 760px)`. */
export function useMedia(query) {
  const [on, setOn] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const list = matchMedia(query);
    const change = () => setOn(list.matches);
    list.addEventListener('change', change);
    change();
    return () => list.removeEventListener('change', change);
  }, [query]);
  return on;
}

export const PHONE = '(max-width: 760px)';
