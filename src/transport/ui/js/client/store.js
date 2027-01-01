// Instance-scoped reactive store & actions for opensecond-memory UIs.
// Zero module-level singletons: multiple widgets or apps can mount side by side with isolated
// state, routing, polling, persistence, and Space scoping.

import { assignHues } from './lib/hues.js';
import { clip, describe, humanise } from './lib/titles.js';
import { fold, indexOf } from './lib/words.js';
import { buildScene } from './map/scene.js';

const PULSE_EVERY = 6_000;
const GLOW = 14_000;
const MOST = 5_000;
const FADING = 0.6;
const PAGES = ['start', 'memories', 'rules', 'digests', 'map', 'connect', 'engine', 'history'];

/** The ways two memories can belong together, read from either end. */
export const KINDS = [
  { id: 'extends', out: 'Related to', back: 'Related to' },
  { id: 'part_of', out: 'Part of', back: 'Includes' },
  { id: 'requires', out: 'Needs', back: 'Needed by' },
  { id: 'solves', out: 'Solves', back: 'Solved by' },
  { id: 'contrasts_with', out: 'Contrasts with', back: 'Contrasts with' },
];
export const kindOf = (id) => KINDS.find((kind) => kind.id === id) ?? KINDS[0];

const MANY = { memory: 'memories' };
export const count = (n, word) => `${n.toLocaleString('en')} ${n === 1 ? word : (MANY[word] ?? `${word}s`)}`;

const inSpace = (s, items) => (s.space ? items.filter((item) => item.space === s.space) : items);
export const shownMemories = (s) => inSpace(s, s.memories);
export const shownLessons = (s) => inSpace(s, s.lessons);
export const canWrite = (s) => Boolean(s.health) && !s.health.readonly && !s.readonlyOverride;
export const isMemoryEnabled = (s) => s.health?.memory_enabled !== false;
export const homeSpace = (s) => s.space ?? s.health?.write_space ?? 'personal';

/** What the memory needs a person for: contradictions first, then rules on trial, then fading. */
export function questions(s) {
  return [
    ...inSpace(s, s.conflicts).map((conflict) => ({
      key: `c|${conflict.space}|${conflict.conflict_id}`,
      kind: 'conflict',
      space: conflict.space,
      conflict,
    })),
    ...inSpace(s, s.lessons)
      .filter((rule) => rule.status === 'trial')
      .map((rule) => ({ key: `r|${rule.lesson_id}`, kind: 'rule', space: rule.space, rule })),
    ...inSpace(s, s.memories)
      .filter((m) => typeof m.strength === 'number' && m.strength < FADING && m.status === 'active')
      .sort((a, b) => a.strength - b.strength)
      .map((memory) => ({ key: `f|${memory.id}`, kind: 'fading', space: memory.space, memory })),
  ].filter((question) => !s.later.has(question.key));
}

export function shallowEqual(a, b) {
  if (Object.is(a, b)) return true;
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
  }
  if (a?.constructor !== Object || b?.constructor !== Object) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => Object.is(a[key], b[key]));
}

const squash = (text) => fold(text).replace(/[^\p{L}\p{N}]+/gu, '');
const only = ({ space, kind, weight, rationale }) => ({ space, kind, weight, rationale });

/**
 * Creates an isolated, instance-scoped reactive memory store backed by `client`.
 *
 * @param {ReturnType<import('./transport.js').createMemoryClient>} client
 * @param {{
 *   initialSpace?: string | null;
 *   lockedSpace?: string | null;
 *   initialPage?: string;
 *   routing?: 'memory' | 'hash' | 'controlled';
 *   pollIntervalMs?: number;
 *   persist?: boolean;
 *   storagePrefix?: string;
 *   readonly?: boolean;
 *   onSelectMemory?: (id: string | null) => void;
 *   onSpaceChange?: (space: string | null) => void;
 *   onNavigate?: (route: { page: string; open: string | null }) => void;
 *   onUnauthorized?: () => void;
 *   onToast?: (toast: { id: number; text: string; quote: string | null; tone: string }) => void;
 * }} [options]
 */
export function createMemoryStore(client, options = {}) {
  const routing = options.routing ?? 'memory';
  const persist = options.persist ?? (routing === 'hash');
  const storagePrefix = options.storagePrefix ?? 'osm';
  const pollIntervalMs = options.pollIntervalMs ?? PULSE_EVERY;
  const lockedSpace = options.lockedSpace ?? null;

  let state = {
    phase: 'loading', // loading | ready | locked | offline
    health: null,
    modelsHealth: null,
    auth: false,
    readonlyOverride: Boolean(options.readonly),
    lockedSpace,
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
    fresh: new Set(),
    used: null,
    space: lockedSpace ?? options.initialSpace ?? null,
    ask: '',
    route: { page: PAGES.includes(options.initialPage) ? options.initialPage : 'start', open: null },
    palette: null,
    composer: null,
    later: new Set(),
    toasts: [],
    theme: 0,
  };

  const watchers = new Set();
  const timers = new Set();
  let disposed = false;
  let stamp = null;
  let mine = new Set();
  let seenUse = 0;
  let toastId = 0;
  let serial = 0;
  let names = { of: null, map: new Map() };
  let memoryPrefs = {};
  let cleanups = [];

  const get = () => state;

  function set(patch) {
    if (disposed) return;
    const prevSpace = state.space;
    const nextPatch = typeof patch === 'function' ? patch(state) : patch;
    if (!nextPatch || Object.keys(nextPatch).length === 0) return;
    state = { ...state, ...nextPatch };
    if (lockedSpace && state.space !== lockedSpace) {
      state = { ...state, space: lockedSpace };
    }
    if (state.space !== prevSpace) {
      options.onSpaceChange?.(state.space);
    }
    for (const watcher of [...watchers]) watcher();
  }

  function subscribe(fn) {
    watchers.add(fn);
    return () => watchers.delete(fn);
  }

  function scheduleTimeout(fn, ms) {
    const id = setTimeout(() => {
      timers.delete(id);
      if (!disposed) fn();
    }, ms);
    timers.add(id);
    return id;
  }

  function recallPref(key, fallback) {
    const full = `${storagePrefix}.${key}`;
    if (!persist || typeof localStorage === 'undefined') {
      return memoryPrefs[full] ?? fallback;
    }
    try {
      return JSON.parse(localStorage.getItem(full)) ?? fallback;
    } catch {
      return fallback;
    }
  }

  function keepPref(key, value) {
    const full = `${storagePrefix}.${key}`;
    memoryPrefs[full] = value;
    if (!persist || typeof localStorage === 'undefined') return;
    try {
      localStorage.setItem(full, JSON.stringify(value));
    } catch {
      // Ignore quota / privacy storage failures.
    }
  }

  const placeOf = (id) => recallPref('places', {})[id];

  function inherit(oldId, newId, place = placeOf(oldId)) {
    if (place && oldId !== newId) {
      keepPref('places', { ...recallPref('places', {}), [newId]: place });
    }
  }

  function named(name) {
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

  const claim = (id) => mine.add(id);

  function toast({ text, quote = null, action = null, run = null, tone = 'plain', time = action ? 9000 : 4200 }) {
    const id = ++toastId;
    const item = { id, text, quote, action, run, tone };
    set((s) => ({ toasts: [...s.toasts.slice(-2), item] }));
    options.onToast?.(item);
    scheduleTimeout(() => dismiss(id), time);
  }

  const dismiss = (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));

  function trouble(err) {
    if (err?.locked) {
      set({ phase: 'locked' });
      options.onUnauthorized?.();
    } else if (err?.offline) {
      set({ phase: 'offline' });
    } else {
      set((s) => ({ phase: s.health ? s.phase : 'offline' }));
      toast({ text: err?.message ?? 'Unexpected memory error', tone: 'bad' });
    }
  }

  function glow(ids) {
    if (!ids.length) return;
    set((s) => ({ fresh: new Set([...s.fresh, ...ids]) }));
    scheduleTimeout(
      () => set((s) => ({ fresh: new Set([...s.fresh].filter((id) => !ids.includes(id))) })),
      GLOW,
    );
  }

  function announce(news) {
    const [first] = news;
    toast(
      news.length === 1
        ? { text: 'Just learned', quote: first.title, action: 'Open', run: () => openMemory(first.id) }
        : { text: `Just learned ${news.length} new things`, action: 'See them', run: () => go('memories') },
    );
  }

  function settle(overview, facts, map, lessons) {
    const before = state;
    const spaces = overview.spaces ?? [];
    const known = spaces.map((s) => s.space);
    const hues = assignHues(known, recallPref('hues', {}));
    keepPref('hues', { ...recallPref('hues', {}), ...hues });

    const memories = facts.map((fact) => {
      const read = describe(fact);
      return {
        ...fact,
        ...read,
        rawTitle: fact.title,
        strength: fact.retrievability ?? null,
        shelfKey: read.shelf ? `${fact.space}|${fact.subject.toLowerCase()}` : null,
        index: indexOf(read.title, read.shelf ?? '', read.text, (fact.tags ?? []).join(' '), fact.space),
        said: indexOf(read.text).title,
      };
    });
    const byId = new Map(memories.map((m) => [m.id, m]));
    const ideas = (map.ideas ?? []).map((idea) => ({ ...idea, title: humanise(idea.title) }));

    const vw = typeof globalThis.innerWidth === 'number' ? globalThis.innerWidth : 1200;
    const vh = typeof globalThis.innerHeight === 'number' ? globalThis.innerHeight : 800;
    const tall = vw < vh * 0.8;
    const homesKey = tall ? 'homes.tall' : 'homes';
    const scene = buildScene({
      memories,
      ideas,
      links: map.links ?? [],
      near: map.near ?? [],
      hues,
      known: new Map(Object.entries(recallPref('places', {}))),
      homes: new Map(Object.entries(recallPref(homesKey, {}))),
      tall,
    });
    const rounded = (spots) =>
      Object.fromEntries([...spots].map(([id, [x, y]]) => [id, [Math.round(x), Math.round(y)]]));
    keepPref('places', rounded(scene.local));
    keepPref(homesKey, rounded(scene.homes));

    const arrived = before.health ? memories.filter((m) => !before.byId.has(m.id)) : [];
    const news = arrived.filter((m) => !mine.has(m.id));
    mine = new Set();

    const nextSpace = lockedSpace ?? (known.includes(before.space) ? before.space : null);

    set({
      phase: 'ready',
      health: overview.health,
      auth: Boolean(overview.auth_required),
      spaces,
      conflicts: overview.attention?.conflicts ?? [],
      lessons: (lessons ?? []).filter((rule) => rule.status !== 'dropped'),
      memories,
      byId,
      ideas: new Map(ideas.map((idea) => [idea.id, idea])),
      links: map.links ?? [],
      near: map.near ?? [],
      basis: map.basis ?? {},
      hues,
      scene,
      space: nextSpace,
    });
    glow(arrived.map((m) => m.id));
    if (news.length) announce(news);
  }

  async function load() {
    try {
      const sp = lockedSpace ?? undefined;
      const [pulse, overview, facts, map, lessons, modelsHealth] = await Promise.all([
        client.pulse(),
        client.overview(sp),
        client.facts({ space: sp, status: 'live', limit: MOST }),
        client.map(sp),
        client.lessons(sp),
        client.modelsHealth ? client.modelsHealth().catch(() => null) : Promise.resolve(null),
      ]);
      if (disposed) return;
      stamp = pulse.stamp;
      settle(overview, facts.facts ?? [], map, lessons.lessons ?? []);
      if (modelsHealth) set({ modelsHealth });
    } catch (err) {
      if (!disposed) trouble(err);
    }
  }

  // ---- routing (hash for standalone, memory/controlled for embedded apps) ----

  function readHashRoute() {
    if (typeof location === 'undefined') return { page: 'start', open: null };
    const [path, query] = location.hash.replace(/^#\/?/, '').split('?');
    return {
      page: PAGES.includes(path) ? path : 'start',
      open: new URLSearchParams(query).get('m'),
    };
  }

  const hashHref = (page, open) =>
    `#/${page === 'start' ? '' : page}${open ? `?m=${encodeURIComponent(open)}` : ''}`;

  function linkTo(page) {
    return routing === 'hash' ? hashHref(page, null) : `#osm-${page}`;
  }

  function applyRoute(route) {
    const prevOpen = state.route.open;
    if (!shallowEqual(route, state.route)) {
      set({ route });
      options.onNavigate?.(route);
      if (route.open !== prevOpen) options.onSelectMemory?.(route.open);
    }
  }

  function go(page, open = null) {
    const targetPage = PAGES.includes(page) ? page : 'start';
    if (routing === 'hash' && typeof history !== 'undefined') {
      history.pushState(null, '', hashHref(targetPage, open));
      applyRoute(readHashRoute());
    } else {
      applyRoute({ page: targetPage, open });
    }
  }

  function openMemory(id) {
    const from = state.route;
    if (from.open === id) return;
    if (routing === 'hash' && typeof history !== 'undefined') {
      const url = hashHref(from.page, id);
      if (from.open) history.replaceState(history.state, '', url);
      else history.pushState({ opened: true }, '', url);
      applyRoute(readHashRoute());
    } else {
      applyRoute({ page: from.page, open: id });
    }
  }

  function closeMemory() {
    if (!state.route.open) return;
    if (routing === 'hash' && typeof history !== 'undefined') {
      if (history.state?.opened) history.back();
      else {
        history.replaceState(null, '', hashHref(state.route.page, null));
        applyRoute(readHashRoute());
      }
    } else {
      applyRoute({ page: state.route.page, open: null });
    }
  }

  function ask(text) {
    set({ ask: text, palette: null });
    if (state.route.page !== 'start' || state.route.open) go('start');
  }

  function start() {
    if (routing === 'hash' && typeof addEventListener === 'function') {
      const arrive = () => applyRoute(readHashRoute());
      const onTheme = () => set((s) => ({ theme: s.theme + 1 }));
      addEventListener('popstate', arrive);
      addEventListener('hashchange', arrive);
      addEventListener('osm:theme', onTheme);
      cleanups.push(() => {
        removeEventListener('popstate', arrive);
        removeEventListener('hashchange', arrive);
        removeEventListener('osm:theme', onTheme);
      });
      arrive();
    }

    if (pollIntervalMs > 0) {
      const check = async () => {
        if (disposed) return;
        if (typeof document !== 'undefined' && document.hidden) return;
        if (state.phase === 'locked' || state.phase === 'loading') return;
        try {
          const pulse = await client.pulse();
          if (disposed) return;
          if (state.phase === 'offline' || pulse.stamp !== stamp) await load();
          const used = (pulse.used ?? []).filter((use) => use.at > seenUse && state.byId.has(use.id));
          if (used.length) {
            seenUse = Math.max(...used.map((use) => use.at));
            const ids = used.map((use) => use.id);
            set({ used: { ids, at: seenUse } });
            glow(ids);
          }
        } catch (err) {
          if (!disposed) trouble(err);
        }
      };
      const interval = setInterval(check, pollIntervalMs);
      cleanups.push(() => clearInterval(interval));
      if (typeof addEventListener === 'function' && typeof document !== 'undefined') {
        addEventListener('focus', check);
        document.addEventListener('visibilitychange', check);
        cleanups.push(() => {
          removeEventListener('focus', check);
          document.removeEventListener('visibilitychange', check);
        });
      }
    }
  }

  function dispose() {
    disposed = true;
    for (const id of timers) clearTimeout(id);
    timers.clear();
    for (const fn of cleanups) fn();
    cleanups = [];
    watchers.clear();
  }

  function bumpTheme() {
    set((s) => ({ theme: s.theme + 1 }));
  }

  function compose(draft = {}) {
    set({ composer: { text: '', kind: 'memory', space: homeSpace(state), ...draft }, palette: null });
  }

  function openPalette(text = '') {
    set({ palette: { text } });
  }

  // ---- mutations / actions ----

  async function attempt(work) {
    try {
      return await work();
    } catch (err) {
      toast({ text: err?.message ?? 'Action failed', tone: 'bad' });
      return null;
    }
  }

  const ownSlot = (name = 'note') => `${name}${Date.now()}${serial++}`;
  const write = (fields) => client.remember({ attribute: ownSlot(), authority: 'owner', source: 'ui', ...fields });

  const actions = {
    remember: ({ space, text }) =>
      attempt(async () => {
        const receipt = await write({ space, value: text.trim() });
        claim(receipt.fact.id);
        await load();
        toast({
          text: 'Remembered',
          quote: get().byId.get(receipt.fact.id)?.title,
          action: 'Open',
          run: () => openMemory(receipt.fact.id),
        });
        return receipt;
      }),

    fulfil: ({ idea, text }) =>
      attempt(async () => {
        const receipt = await write({ space: idea.space, value: text.trim(), title: idea.title });
        const links = get().links.filter((l) => l.from === idea.id || l.to === idea.id);
        const swap = (id) => (id === idea.id ? receipt.fact.id : id);
        for (const l of links) {
          await client.link({ ...only(l), from: swap(l.from), to: swap(l.to) });
          for (const [from, to] of l.stored) {
            await client.unlink({ space: l.space, from, to, kind: l.kind });
          }
        }
        inherit(idea.id, receipt.fact.id);
        claim(receipt.fact.id);
        await load();
        toast({ text: 'Remembered', quote: idea.title, action: 'Open', run: () => openMemory(receipt.fact.id) });
        return receipt;
      }),

    rememberAll: ({ space, parts }) =>
      attempt(async () => {
        for (const part of parts) {
          const own = part.topic ? { subject: part.topic, attribute: ownSlot('item') } : {};
          const receipt = await write({ space, value: part.text, ...own });
          claim(receipt.fact.id);
        }
        await load();
        toast({ text: `Remembered ${count(parts.length, 'thing')}` });
        return true;
      }),

    distil: ({ space, text }) =>
      attempt(async () => {
        const receipt = await client.ingest({ space, text });
        (receipt.fact_ids ?? []).forEach(claim);
        await load();
        toast({
          text: receipt.stored
            ? `Remembered ${count(receipt.stored, 'thing')}`
            : 'All of that was already known',
        });
        return receipt;
      }),

    revise: (memory, text) =>
      attempt(async () => {
        const receipt = await client.reviseFact({ space: memory.space, fact_id: memory.id, value: text.trim() });
        inherit(memory.id, receipt.fact.id);
        claim(receipt.fact.id);
        await load();
        openMemory(receipt.fact.id);
        toast({
          text: receipt.fact.id === memory.id
            ? 'Nothing changed'
            : 'Saved. The old wording is kept below it.',
        });
        return receipt;
      }),

    forget: (memory) =>
      attempt(async () => {
        const links = get().links.filter((l) => l.from === memory.id || l.to === memory.id);
        const place = placeOf(memory.id);
        await client.forgetFact({ space: memory.space, fact_id: memory.id });
        if (get().route.open === memory.id) closeMemory();
        await load();
        toast({
          text: 'Forgotten',
          quote: memory.title,
          action: 'Undo',
          run: () => actions.restore(memory, links, place),
        });
        return true;
      }),

    restore: (memory, links, place) =>
      attempt(async () => {
        const receipt = await client.remember({
          space: memory.space,
          subject: memory.subject,
          attribute: memory.attribute,
          value: memory.value,
          title: memory.rawTitle,
          category: memory.category,
          authority: memory.authority,
          source: memory.source,
          evidence: memory.evidence,
          tags: memory.tags,
          pinned: memory.pinned,
        });
        const swap = (id) => (id === memory.id ? receipt.fact.id : id);
        for (const l of links) {
          await client.link({ ...only(l), from: swap(l.from), to: swap(l.to) });
        }
        inherit(memory.id, receipt.fact.id, place);
        claim(receipt.fact.id);
        await load();
        toast({
          text: 'Back again',
          quote: memory.title,
          action: 'Open',
          run: () => openMemory(receipt.fact.id),
        });
      }),

    pin: (memory, pinned = !memory.pinned) =>
      attempt(async () => {
        await client.pinFact({ space: memory.space, fact_id: memory.id, pinned });
        await load();
        toast({ text: pinned ? 'Pinned. Your apps see it first.' : 'Unpinned' });
      }),

    boost: (memory) =>
      attempt(async () => {
        const receipt = await client.review({ space: memory.space, item_id: memory.id, outcome: 'boost' });
        await load();
        toast({
          text: `Strong again for about ${count(Math.max(1, Math.round(receipt.next_interval_days)), 'day')}`,
        });
      }),

    link: ({ space, from, to, kind }) =>
      attempt(async () => {
        await client.link({ space, from, to, kind });
        await load();
        toast({
          text: 'Linked',
          action: 'Undo',
          run: () => actions.unlink({ space, kind, stored: [[from, to]] }),
        });
      }),

    unlink: ({ space, kind, stored }) =>
      attempt(async () => {
        for (const [from, to] of stored) await client.unlink({ space, from, to, kind });
        await load();
        toast({ text: 'Link removed' });
      }),

    resolve: (conflict, claimId) =>
      attempt(async () => {
        await client.resolveConflict({ space: conflict.space, conflict_id: conflict.conflict_id, claim_id: claimId });
        await load();
        toast({ text: 'Settled. The other version moved to history.' });
      }),

    addRule: ({ space, text, standing }) =>
      attempt(async () => {
        const rule = await client.addLesson({ space, rule: text.trim(), standing });
        await load();
        toast({
          text: standing ? 'New rule. Your apps follow it from now on.' : 'Rule on trial',
          quote: clip(rule.rule, 60),
        });
        return rule;
      }),

    keepRule: (rule) =>
      attempt(async () => {
        await client.promoteLesson({ space: rule.space, lesson_id: rule.lesson_id });
        await load();
        toast({ text: 'Your apps follow it from now on' });
      }),

    dropRule: (rule) =>
      attempt(async () => {
        await client.dropLesson({ space: rule.space, lesson_id: rule.lesson_id });
        await load();
        toast({
          text: 'Rule dropped',
          action: 'Undo',
          run: () => actions.addRule({ space: rule.space, text: rule.rule, standing: rule.status === 'standing' }),
        });
      }),

    summarise: (spaces) =>
      attempt(async () => {
        let written = 0;
        for (const space of spaces) written += (await client.consolidate({ space })).living_rollups;
        toast({ text: written ? `Wrote ${count(written, 'digest')}` : 'Not enough to write a digest yet' });
        return written;
      }),

    setMode: (id, mode) =>
      attempt(async () => (await client.setModuleMode({ module_id: id, mode })).manifest),

    refreshModels: () =>
      attempt(async () => {
        if (!client.modelsHealth) return null;
        const report = await client.modelsHealth();
        set({ modelsHealth: report });
        return report;
      }),

    setMemoryEnabled: (enabled) =>
      attempt(async () => {
        if (!client.setSwitch) return null;
        const res = await client.setSwitch(Boolean(enabled));
        const on = Boolean(res.enabled);
        set((s) => ({
          health: s.health ? { ...s.health, memory_enabled: on } : s.health,
        }));
        await load();
        toast({
          text: on
            ? 'Memory is on. Your apps can save and look up again.'
            : 'Memory is off for all apps. Nothing is saved or looked up.',
        });
        return on;
      }),

    copy: async (text, said = 'Copied') => {
      try {
        await navigator.clipboard.writeText(text);
        toast({ text: said });
        return true;
      } catch {
        toast({ text: 'The browser did not allow copying', tone: 'bad' });
        return false;
      }
    },
  };

  return {
    client,
    routing,
    get,
    set,
    subscribe,
    load,
    start,
    dispose,
    bumpTheme,
    compose,
    openPalette,
    recall: recallPref,
    keep: keepPref,
    go,
    linkTo,
    openMemory,
    closeMemory,
    ask,
    toast,
    dismiss,
    named,
    claim,
    placeOf,
    inherit,
    actions,
  };
}
