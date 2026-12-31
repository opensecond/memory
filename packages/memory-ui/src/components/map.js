// The map as a component, small pieces of it for cards, and the preview that follows the pointer.

import { html, useEffect, useLayoutEffect, useRef, useState } from '../vendor/preact-htm.js';
import { Chart, drawPatch, readTheme } from '@opensecond/memory-client/map';
import { oneLine } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { clarity, Moon, SpaceTag, useSeen } from './bits.js';

/**
 * @param view   What to emphasise: `{ selected, hits, space, insets, threads }`.
 * @param focus  What the camera should show: `{ key, ids, closest }`. A new `key` moves it.
 * @param onReady Receives the chart, for zoom buttons.
 */
export function MapCanvas({ glance = false, label, view = {}, focus = { key: '' }, onPick, onLand, onLink, onReady, still = false }) {
  const canvas = useRef(null);
  const chart = useRef(null);
  const latest = useRef({});
  const [hover, setHover] = useState(null);
  const pause = useRef(0);
  const { scene, theme, fresh } = useMemory((s) => ({ scene: s.scene, theme: s.theme, fresh: s.fresh }));
  latest.current = { onPick, onLand, onLink };

  useLayoutEffect(() => {
    const on = {
      // Names light up at once; the preview waits until the pointer rests.
      hover: (next) => {
        clearTimeout(pause.current);
        if (next) pause.current = setTimeout(() => setHover(next), 320);
        else setHover(null);
      },
      pick: (id, idea) => latest.current.onPick?.(id, idea),
      land: (space) => latest.current.onLand?.(space),
      link: onLink && ((link) => latest.current.onLink(link)),
    };
    chart.current = new Chart(canvas.current, { glance, on });
    onReady?.(chart.current);
    return () => {
      clearTimeout(pause.current);
      chart.current.destroy();
    };
  }, []);

  useLayoutEffect(() => chart.current.setTheme(), [theme]);
  useLayoutEffect(() => {
    const { insets = {} } = view;
    chart.current.setView({ selected: null, hits: null, space: null, threads: true, ...view, insets, fresh });
  }, [view.selected, view.hits, view.space, view.threads, fresh, ...Object.values(view.insets ?? {})]);
  useLayoutEffect(() => {
    if (scene) chart.current.setScene(scene);
  }, [scene]);
  useLayoutEffect(() => {
    const { ids = null, closest = 1.7 } = focus;
    chart.current.frame({ ids, closest });
  }, [focus.key]);

  return html`<div class="map" data-glance=${glance}>
    <canvas ref=${canvas} tabindex=${glance ? -1 : 0} role=${glance ? 'img' : 'application'} aria-label=${label}></canvas>
    ${hover && !still && hover.id !== view.selected && html`<${Peek} key=${hover.id} ...${hover} room=${chart.current.room()} />`}
  </div>`;
}

/** A glimpse of the memory under the pointer. */
function Peek({ id, around, room }) {
  const store = useMemoryStore();
  const s = store.get();
  const memory = s.byId.get(id);
  const idea = memory ? null : s.ideas.get(id);
  if (!memory && !idea) return null;
  const [left, top] = beside(around, room);
  const style = { left: `${left}px`, top: `${top}px` };
  return html`<div class="peek" style=${style} role="status">
    <${SpaceTag} space=${(memory ?? idea).space} />
    <b dir="auto">${(memory ?? idea).title}</b>
    ${memory && !memory.statement && html`<p dir="auto">${oneLine(memory.text.slice(0, 220))}</p>`}
    ${idea && html`<p>${idea.about ?? 'Linked from other memories, but nobody has written it down yet.'}</p>`}
    ${memory && html`<span class="peek-foot" data-hue=${s.hues[memory.space]}><${Moon} strength=${memory.strength} size=${12} />${clarity(memory.strength)}</span>`}
  </div>`;
}

const PEEK = { w: 284, h: 176 };

/** The nearest free spot next to a memory and its neighbours, inside the uncovered part of the map. */
function beside({ left, right, top, bottom, x, y }, room) {
  const fit = (value, size, from, to) => Math.max(from + 12, Math.min(value, to - size - 12));
  const spots = [
    [right + 10, y - 40],
    [left - PEEK.w - 10, y - 40],
    [x - PEEK.w / 2, bottom + 12],
    [x - PEEK.w / 2, top - PEEK.h - 12],
  ].filter(([l, t], i) => (i < 2 ? l > room.left + 12 && l + PEEK.w < room.right - 12 : t > room.top + 12 && t + PEEK.h < room.bottom - 12));
  const far = ([l, t]) => Math.hypot(l + PEEK.w / 2 - x, t + PEEK.h / 2 - y);
  const [l, t] = spots.sort((a, b) => far(a) - far(b))[0] ?? [x + 24, y + 24];
  return [fit(l, PEEK.w, room.left, room.right), fit(t, PEEK.h, room.top, room.bottom)];
}

/** The ground around one memory, drawn once it comes near the screen. */
export function Patch({ id, zoom = 1.15, shiftX = 0, shiftY = 0, names = false, cls = '' }) {
  const canvas = useRef(null);
  const seen = useSeen(canvas);
  const { scene, theme } = useMemory((s) => ({ scene: s.scene, theme: s.theme }));
  useEffect(() => {
    if (!seen || !scene) return undefined;
    const draw = () => drawPatch(canvas.current, scene, readTheme(canvas.current), { id, zoom, shiftX, shiftY, names });
    draw();
    document.fonts?.ready.then(() => canvas.current && draw());
    const sizes = new ResizeObserver(draw);
    sizes.observe(canvas.current);
    return () => sizes.disconnect();
  }, [seen, scene, theme, id, zoom, shiftX, shiftY, names]);
  return html`<canvas ref=${canvas} class=${`patch ${cls}`} aria-hidden="true"></canvas>`;
}
