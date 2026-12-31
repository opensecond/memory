// What the page knows, and the only place it is loaded from the service.

import { useLayoutEffect, useReducer, useRef } from '../vendor/preact-htm.js';
import { api } from './api.js';
import { assignHues } from './lib/hues.js';
import { describe, humanise } from './lib/titles.js';
import { fold, indexOf } from './lib/words.js';
import { buildScene } from './map/scene.js';

const PULSE_EVERY = 6_000;
const GLOW = 14_000;
const MOST = 5_000;

/** Below this strength a memory is worth asking about. */
const FADING = 0.6;

let state = {
  phase: 'loading', // loading | ready | locked | offline
  health: null,
  auth: false,
  spaces: [],
  conflicts: [],
  lessons: [],
  memories: [],
  byId: new Map(),
  ideas: new Map(),
  links: [],
  near: [],
  basis: {},
  hues: {},
  scene: null,
  fresh: new Set(), // memories that just arrived or were just used, for the rings on the map
  used: null, // { ids, at } of what connected apps recalled last
  space: null, // the Space being looked at, or null for all
  ask: '',
  route: { page: 'start', open: null },
  palette: null, // null, or { text } while the command bar is open
  composer: null, // null, or { text, kind, space, idea } while something is being written
  later: new Set(), // questions put off until the page is opened again
  toasts: [],
  theme: 0, // changes whenever the colours do
};

const watchers = new Set();

export const get = () => state;

export function set(patch) {
  state = { ...state, ...(typeof patch === 'function' ? patch(state) : patch) };
  for (const watcher of [...watchers]) watcher();
}

/** Subscribes a component to the part of the state it picks. */
export function use(pick) {
  const [, redraw] = useReducer((n) => n + 1, 0);
  const latest = useRef(null);
  const value = pick(state);
  latest.current = { pick, value };
  useLayoutEffect(() => {
    const check = () => same(latest.current.pick(state), latest.current.value) || redraw();
    watchers.add(check);
    check();
    return () => watchers.delete(check);
  }, []);
  return value;
}

/** Equal, or arrays and plain objects whose entries are. */
function same(a, b) {
  if (Object.is(a, b)) return true;
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
  if (a?.constructor !== Object || b?.constructor !== Object) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => Object.is(a[key], b[key]));
}

// ---- picks used by several pages ----

const inSpace = (s, items) => (s.space ? items.filter((item) => item.space === s.space) : items);

export const shownMemories = (s) => inSpace(s, s.memories);
export const shownLessons = (s) => inSpace(s, s.lessons);

/** What the memory needs a person for: contradictions first, then rules on trial, then fading. */
export function questions(s) {
  return [
    ...inSpace(s, s.conflicts).map((conflict) => ({ key: `c|${conflict.space}|${conflict.conflict_id}`, kind: 'conflict', space: conflict.space, conflict })),
    ...inSpace(s, s.lessons)
      .filter((rule) => rule.status === 'trial')
      .map((rule) => ({ key: `r|${rule.lesson_id}`, kind: 'rule', space: rule.space, rule })),
    ...inSpace(s, s.memories)
      .filter((m) => typeof m.strength === 'number' && m.strength < FADING && m.status === 'active')
      .sort((a, b) => a.strength - b.strength)
      .map((memory) => ({ key: `f|${memory.id}`, kind: 'fading', space: memory.space, memory })),
  ].filter((question) => !s.later.has(question.key));
}

export const canWrite = (s) => Boolean(s.health) && !s.health.readonly;

/** The Space new memories go to unless someone picks another. */
export const homeSpace = (s) => s.space ?? s.health?.write_space ?? 'personal';

const squash = (text) => fold(text).replace(/[^\p{L}\p{N}]+/gu, '');
let names = { of: null, map: new Map() };

/** Finds the memory that `[[a name]]` means, by title or by the file it was imported from. */
export function named(name) {
  if (names.of !== state.memories) {
    names = { of: state.memories, map: new Map() };
    for (const m of state.memories) {
      const stem = /^import:(?:.*\/)?(.+?)\.\w+$/.exec(m.source)?.[1];
      for (const key of [m.rawTitle, m.title, stem]) {
        if (key && !names.map.has(squash(key))) names.map.set(squash(key), m);
      }
    }
  }
  return names.map.get(squash(name)) ?? null;
}

// ---- small stored preferences ----

export function recall(key, fallback) {
  try {
    return JSON.parse(localStorage.getItem(key)) ?? fallback;
  } catch {
    return fallback;
  }
}

export function keep(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage is a convenience: without it colours and positions are worked out again.
  }
}

export const placeOf = (id) => recall('osm.places', {})[id];

/** Lets the next version of a memory stay at the same spot on the map. */
export function inherit(oldId, newId, place = placeOf(oldId)) {
  if (place && oldId !== newId) keep('osm.places', { ...recall('osm.places', {}), [newId]: place });
}

// ---- loading ----

let stamp = null;
let mine = new Set();
let seenUse = 0;

/** Marks memories this page created, so they are not announced as news. */
export const claim = (id) => mine.add(id);

export async function load() {
  try {
    const pulse = await api('pulse');
    const [overview, facts, map, lessons] = await Promise.all([
      api('overview'),
      api(`facts?status=live&limit=${MOST}`),
      api('map'),
      api('lessons'),
    ]);
    stamp = pulse.stamp;
    settle(overview, facts.facts, map, lessons.lessons);
  } catch (err) {
    trouble(err);
  }
}

function trouble(err) {
  if (err.locked) set({ phase: 'locked' });
  else if (err.offline) set({ phase: 'offline' });
  else {
    set((s) => ({ phase: s.health ? s.phase : 'offline' }));
    toast({ text: err.message, tone: 'bad' });
  }
}

function settle(overview, facts, map, lessons) {
  const before = state;
  const spaces = overview.spaces;
  const known = spaces.map((s) => s.space);
  const hues = assignHues(known, recall('osm.hues', {}));
  keep('osm.hues', { ...recall('osm.hues', {}), ...hues });

  const memories = facts.map((fact) => {
    const read = describe(fact);
    return {
      ...fact,
      ...read,
      rawTitle: fact.title,
      strength: fact.retrievability ?? null,
      shelfKey: read.shelf ? `${fact.space}|${fact.subject.toLowerCase()}` : null,
      index: indexOf(read.title, read.shelf ?? '', read.text, fact.tags.join(' '), fact.space),
      said: indexOf(read.text).title,
    };
  });
  const byId = new Map(memories.map((m) => [m.id, m]));
  const ideas = map.ideas.map((idea) => ({ ...idea, title: humanise(idea.title) }));

  const tall = innerWidth < innerHeight * 0.8;
  const homes = tall ? 'osm.homes.tall' : 'osm.homes';
  const scene = buildScene({
    memories,
    ideas,
    links: map.links,
    near: map.near,
    hues,
    known: new Map(Object.entries(recall('osm.places', {}))),
    homes: new Map(Object.entries(recall(homes, {}))),
    tall,
  });
  const rounded = (spots) => Object.fromEntries([...spots].map(([id, [x, y]]) => [id, [Math.round(x), Math.round(y)]]));
  keep('osm.places', rounded(scene.local));
  keep(homes, rounded(scene.homes));

  const arrived = before.health ? memories.filter((m) => !before.byId.has(m.id)) : [];
  const news = arrived.filter((m) => !mine.has(m.id));
  mine = new Set();

  set({
    phase: 'ready',
    health: overview.health,
    auth: overview.auth_required,
    spaces,
    conflicts: overview.attention.conflicts,
    lessons: lessons.filter((rule) => rule.status !== 'dropped'),
    memories,
    byId,
    ideas: new Map(ideas.map((idea) => [idea.id, idea])),
    links: map.links,
    near: map.near,
    basis: map.basis,
    hues,
    scene,
    space: known.includes(before.space) ? before.space : null,
  });
  glow(arrived.map((m) => m.id));
  if (news.length) announce(news);
}

/** Rings on the map around memories that something just happened to. */
function glow(ids) {
  if (!ids.length) return;
  set((s) => ({ fresh: new Set([...s.fresh, ...ids]) }));
  setTimeout(() => set((s) => ({ fresh: new Set([...s.fresh].filter((id) => !ids.includes(id))) })), GLOW);
}

function announce(news) {
  const [first] = news;
  toast(
    news.length === 1
      ? { text: 'Just learned', quote: first.title, action: 'Open', run: () => openMemory(first.id) }
      : { text: `Just learned ${news.length} new things`, action: 'See them', run: () => go('memories') },
  );
}

/** Watches for what other apps save and recall while this page is open. */
export function keepFresh() {
  const check = async () => {
    if (document.hidden || state.phase === 'locked' || state.phase === 'loading') return;
    try {
      const pulse = await api('pulse');
      if (state.phase === 'offline' || pulse.stamp !== stamp) await load();
      const used = pulse.used.filter((use) => use.at > seenUse && state.byId.has(use.id));
      if (used.length) {
        seenUse = Math.max(...used.map((use) => use.at));
        const ids = used.map((use) => use.id);
        set({ used: { ids, at: seenUse } });
        glow(ids);
      }
    } catch (err) {
      trouble(err);
    }
  };
  setInterval(check, PULSE_EVERY);
  addEventListener('focus', check);
  document.addEventListener('visibilitychange', check);
}

// ---- where the reader is ----

const PAGES = ['start', 'memories', 'rules', 'digests', 'map', 'connect', 'engine', 'history'];

function readRoute() {
  const [path, query] = location.hash.replace(/^#\/?/, '').split('?');
  return {
    page: PAGES.includes(path) ? path : 'start',
    open: new URLSearchParams(query).get('m'),
  };
}

const href = (page, open) => `#/${page === 'start' ? '' : page}${open ? `?m=${encodeURIComponent(open)}` : ''}`;
export const linkTo = (page) => href(page, null);

export function go(page, open = null) {
  history.pushState(null, '', href(page, open));
  arrive();
}

/** Opens a memory beside whatever is on screen. The back button closes it again. */
export function openMemory(id) {
  const from = state.route;
  if (from.open === id) return;
  const url = href(from.page, id);
  if (from.open) history.replaceState(history.state, '', url);
  else history.pushState({ opened: true }, '', url);
  arrive();
}

export function closeMemory() {
  if (!state.route.open) return;
  if (history.state?.opened) history.back();
  else {
    history.replaceState(null, '', href(state.route.page, null));
    arrive();
  }
}

/** Asks a question from anywhere: the start page shows the answers beside the map. */
export function ask(text) {
  set({ ask: text, palette: null });
  if (state.route.page !== 'start' || state.route.open) go('start');
}

function arrive() {
  const route = readRoute();
  set((s) => (same(route, s.route) ? {} : { route }));
}

export function watchRoute() {
  addEventListener('popstate', arrive);
  addEventListener('hashchange', arrive);
  addEventListener('osm:theme', () => set((s) => ({ theme: s.theme + 1 })));
  arrive();
}

// ---- short messages ----

let toastId = 0;

/** Shows a message at the bottom. `action` and `run` add one button, such as Undo. */
export function toast({ text, quote = null, action = null, run = null, tone = 'plain', time = action ? 9000 : 4200 }) {
  const id = ++toastId;
  set((s) => ({ toasts: [...s.toasts.slice(-2), { id, text, quote, action, run, tone }] }));
  setTimeout(() => dismiss(id), time);
}

export const dismiss = (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
