// Everything that is remembered: memories as cards, the rules apps follow, and digests.

import { canWrite, count, shownLessons, shownMemories } from '@opensecond/memory-client';
import {
  ago,
  clip,
  entries,
  fullDate,
  humanise,
  inlineText,
  oneLine,
  readable,
  search,
  shortDate,
  terms,
} from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useMemo, useState } from '../vendor/preact-htm.js';
import { Count, Icon, Moon, SpaceTag } from '../components/bits.js';
import { Masonry } from '../components/card.js';
import { OneForAll, OneStory, Shore } from '../components/pictures.js';
import { Prose } from '../components/prose.js';

function Head({ title, page, hideTabs = false, children }) {
  const store = useMemoryStore();
  const { memories, rules } = useMemory((s) => ({ memories: shownMemories(s).length, rules: shownLessons(s).length }));
  const nav = (id) => (e) => {
    if (store.routing !== 'hash') {
      e.preventDefault();
      store.go(id);
    }
  };
  const tab = (id, label, n) => html`<a href=${store.linkTo(id)} onClick=${nav(id)} aria-current=${id === page ? 'page' : undefined}>${label}${n > 0 && html` <${Count} n=${n} />`}</a>`;
  return html`<header class="page-head">
    <h1>${title}</h1>
    ${!hideTabs && html`<nav class="seg" aria-label="What to show">${tab('memories', 'Memories', memories)}${tab('rules', 'Rules', rules)}${tab('digests', 'Digests')}</nav>`}
    <div class="page-tools">${children}</div>
  </header>`;
}

export function Memories({ hideTabs = false, onSelect = null } = {}) {
  const store = useMemoryStore();
  const shown = useMemory(shownMemories);
  const writable = useMemory(canWrite);
  const [text, setText] = useState('');
  const [by, setBy] = useState(() => store.recall('by', 'newest'));
  const wanted = useMemo(() => (text.trim() ? terms(text) : null), [text]);
  const list = useMemo(
    () => (text.trim() ? search(shown, text) : [...shown].sort((a, b) => b.pinned - a.pinned || b.created_at - a.created_at)),
    [shown, text],
  );
  const choose = (value) => {
    store.keep('by', value);
    setBy(value);
  };
  return html`<main class="page">
    <${Head} title="Memories" page="memories" hideTabs=${hideTabs}>
      <label class="filter"><${Icon} name="search" size=${16} /><input type="search" dir="auto" placeholder="Filter" aria-label="Filter memories" value=${text} onInput=${(e) => setText(e.currentTarget.value)} /></label>
      <div class="seg" role="group" aria-label="Order"><button type="button" aria-pressed=${by === 'newest'} onClick=${() => choose('newest')}>Newest</button>
        <button type="button" aria-pressed=${by === 'topic'} onClick=${() => choose('topic')}>By topic</button></div>
    <//>
    ${!list.length
      ? html`<div class="nothing">${!text && html`<${Shore} />`}<h2>${text ? 'No memory has those words' : 'Nothing here yet'}</h2>
          ${writable && html`<button type="button" class="btn line" onClick=${() => store.compose({ text })}><${Icon} name="plus" size=${16} /> Remember ${text ? html`<q>${text}</q>` : 'something'}</button>`}</div>`
      : by === 'topic' && !text
        ? html`<${Topics} memories=${list} onSelect=${onSelect} />`
        : html`<${Masonry} memories=${list} wanted=${wanted} onSelect=${onSelect} />`}
  </main>`;
}

function Topics({ memories, onSelect }) {
  const { topics, rest } = useMemo(() => {
    const groups = new Map();
    for (const m of memories) {
      if (!m.shelfKey) continue;
      if (!groups.has(m.shelfKey)) groups.set(m.shelfKey, []);
      groups.get(m.shelfKey).push(m);
    }
    const found = [...groups.values()]
      .filter((g) => g.length > 1)
      .sort((a, b) => Math.max(...b.map((m) => m.created_at)) - Math.max(...a.map((m) => m.created_at)) || b.length - a.length);
    const taken = new Set(found.flat());
    return { topics: found, rest: memories.filter((m) => !taken.has(m)) };
  }, [memories]);
  return html`${topics.map((group) => html`<section class="topic" key=${group[0].shelfKey}>
      <h2 dir="auto">${group[0].shelf}<${Count} n=${group.length} /><${SpaceTag} space=${group[0].space} /></h2>
      <${Masonry} memories=${group} showShelf=${false} page=${12} onSelect=${onSelect} />
    </section>`)}
    ${rest.length > 0 && html`<section class="topic">${topics.length > 0 && html`<h2>Everything else<${Count} n=${rest.length} /></h2>`}<${Masonry} memories=${rest} onSelect=${onSelect} /></section>`}`;
}

export function Rules({ hideTabs = false } = {}) {
  const store = useMemoryStore();
  const rules = useMemory(shownLessons);
  const writable = useMemory(canWrite);
  const standing = rules.filter((r) => r.status === 'standing');
  const trial = rules.filter((r) => r.status === 'trial');
  const add = writable && html`<button type="button" class="btn line" onClick=${() => store.compose({ kind: 'rule' })}><${Icon} name="plus" size=${16} /> Add a rule</button>`;
  return html`<main class="page">
    <${Head} title="Rules" page="rules" hideTabs=${hideTabs}>${rules.length > 0 && add}<//>
    ${!rules.length && html`<div class="nothing"><${OneForAll} /><h2>No rules yet</h2><p>When you correct an app, it writes the lesson here. You decide whether it becomes a rule for all of them.</p>${add}</div>`}
    <div class="rules">
      ${trial.length > 0 && html`<section><h2>On trial <${Count} n=${trial.length} /></h2><p class="lead">Your apps try these. Keep the ones that help.</p>
        ${trial.map((rule) => html`<${RuleRow} key=${rule.lesson_id} rule=${rule} writable=${writable} />`)}</section>`}
      ${standing.length > 0 && html`<section><h2>Always <${Count} n=${standing.length} /></h2><p class="lead">Every connected app reads these before it starts.</p>
        ${standing.map((rule) => html`<${RuleRow} key=${rule.lesson_id} rule=${rule} writable=${writable} />`)}</section>`}
    </div>
  </main>`;
}

function RuleRow({ rule, writable }) {
  const store = useMemoryStore();
  const hue = useMemory((s) => s.hues[rule.space]);
  const trial = rule.status === 'trial';
  return html`<article class="rule" data-hue=${hue} data-trial=${trial}>
    <span class="rule-mark"><${Icon} name=${trial ? 'clock' : 'check'} size=${16} /></span>
    <div><b dir="auto">${rule.rule}</b>
      ${rule.said && html`<p dir="auto">You said: “${rule.said}”</p>`}
      ${rule.wrong && html`<p dir="auto">What went wrong: ${rule.wrong}</p>`}
      <footer><${SpaceTag} space=${rule.space} /><span>${trial ? 'Since' : 'A rule since'} ${shortDate(rule.promoted_at ?? rule.created_at)}</span></footer></div>
    ${writable && html`<div class="rule-do">
      ${trial && html`<button type="button" class="btn small" onClick=${() => store.actions.keepRule(rule)}>Always</button>`}
      <button type="button" class="btn ${trial ? 'line' : 'quiet'} small" onClick=${() => store.actions.dropRule(rule)}>Drop</button></div>`}
  </article>`;
}

const FAMILIES = {
  topic_arc: 'From the start until now',
  entity_timeline: 'Everything about',
  category_inventory: 'Everything of one kind',
};

export function Digests({ hideTabs = false } = {}) {
  const store = useMemoryStore();
  const { space, writable, spaces, memories } = useMemory((s) => ({
    space: s.space,
    writable: canWrite(s),
    spaces: s.spaces,
    memories: s.memories,
  }));
  const [view, setView] = useState(null);
  const [busy, setBusy] = useState(false);
  const read = () =>
    store.client
      .rollups(space ?? '*')
      .then(setView, () => setView({ living_rollups: [], episode_cards: [], cursors: [] }));
  useEffect(() => { read(); }, [store, space, memories]);
  const refresh = async () => {
    setBusy(true);
    await store.actions.summarise(space ? [space] : spaces.map((s) => s.space));
    await read();
    setBusy(false);
  };
  if (!view) return html`<main class="page"><${Head} title="Digests" page="digests" hideTabs=${hideTabs} /></main>`;
  const last = Math.max(0, ...(view.cursors ?? []).map((c) => c.updated_at));
  const digests = readable(view.living_rollups ?? []);
  const write = writable && html`<button type="button" class="btn line" disabled=${busy} onClick=${refresh}>${busy ? 'Reading…' : digests.length ? 'Write again' : 'Write digests'}</button>`;
  return html`<main class="page">
    <${Head} title="Digests" page="digests" hideTabs=${hideTabs}>
      ${last > 0 && html`<span class="aside">Written ${ago(last)}</span>`}
      ${digests.length > 0 && write}
    <//>
    ${!digests.length && html`<div class="nothing"><${OneStory} /><h2>No digests yet</h2><p>A digest pulls ${count(memories.length, 'memory')} together by topic, person and time, so long questions get short answers.</p>${memories.length > 0 && write}</div>`}
    <div class="digests">${digests.map((d) => html`<${Digest} key=${`${d.space}|${d.kind}|${d.rollup_key}`} digest=${d} />`)}</div>
  </main>`;
}

const FIRST = 5;

function Digest({ digest }) {
  const store = useMemoryStore();
  const hue = useMemory((s) => s.hues[digest.space]);
  const [open, setOpen] = useState(false);
  const list = useMemo(() => {
    const byId = store.get().byId;
    const at = (entry) => byId.get(entry.id)?.created_at ?? entry.at ?? 0;
    return entries(digest.body_md)?.sort((a, b) => at(a) - at(b)) ?? null;
  }, [store, digest]);
  const body = useMemo(() => (list ? '' : digest.body_md.replace(/^\s*#{1,6}\s+.*\n+/, '')), [digest, list]);
  const long = list ? list.length > FIRST : body.length > 420;
  const topic = (digest.topics ?? []).filter(Boolean).slice(0, 3).map(humanise).join(', ');
  return html`<article class="digest" data-hue=${hue} data-open=${open || !long}>
    <header><span>${FAMILIES[digest.kind] ?? humanise(digest.kind)}</span><${SpaceTag} space=${digest.space} /></header>
    <h3 dir="auto">${topic || 'The story so far'}</h3>
    ${list
      ? html`<ol class="trail">${list.slice(0, open ? list.length : FIRST).map((entry) => html`<${Entry} key=${entry.id} entry=${entry} />`)}</ol>`
      : html`<div class="digest-body"><${Prose} source=${body} /></div>`}
    ${long && html`<button type="button" class="btn quiet small" aria-expanded=${open} onClick=${() => setOpen(!open)}>${open ? 'Show less' : list ? `Show all ${list.length}` : 'Read all'}</button>`}
  </article>`;
}

function Entry({ entry }) {
  const store = useMemoryStore();
  const memory = store.get().byId.get(entry.id);
  const at = memory?.created_at ?? entry.at;
  return html`<li>
    ${memory
      ? html`<button type="button" class="trail-open" onClick=${() => store.openMemory(memory.id)}><${Moon} strength=${memory.strength} size=${13} /><b dir="auto">${memory.title}</b></button>`
      : html`<span class="trail-open"><i class="hollow"></i><span dir="auto">${inlineText(entry.text)}</span></span>`}
    ${at && html`<time title=${fullDate(at)}>${shortDate(at)}</time>`}
    ${memory && !memory.statement && html`<p dir="auto">${clip(oneLine(memory.text.slice(0, 200)), 130)}</p>`}
  </li>`;
}
