// Home: one question box over the map. Asking turns the map to the answers.

import { canWrite, count, questions, shownMemories } from '@opensecond/memory-client';
import { ago, clip, differences, greeting, oneLine, shortDate, toText, trust } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useLayoutEffect, useMemo, useRef, useState } from '../vendor/preact-htm.js';
import { Answers, sift, useRecall } from '../components/answers.js';
import { clarity, Icon, IconButton, Keys, modKey, Moon, PHONE, SpaceTag, useMedia } from '../components/bits.js';
import { MemoryRow } from '../components/card.js';
import { MapCanvas } from '../components/map.js';
import { ModelsOffer } from '../components/models.js';
import { Shore } from '../components/pictures.js';
import { Connect } from './room.js';

export function Start() {
  const { memories, space, text, writable } = useMemory((s) => ({
    memories: s.memories,
    space: s.space,
    text: s.ask,
    writable: canWrite(s),
  }));
  if (!memories.length) return html`<${Empty} writable=${writable} />`;
  return html`<${Known} space=${space} text=${text} writable=${writable} />`;
}

function Known({ space, text, writable }) {
  const store = useMemoryStore();
  const phone = useMedia(PHONE);
  const { used, selected } = useMemory((s) => ({ used: s.used, selected: s.route.open }));
  const shown = useMemory(shownMemories);
  const found = useRecall(text, space);
  const [pointed, setPointed] = useState(null);
  const asking = text.trim().length > 1;
  const hero = useRef(null);
  const [heroEnd, setHeroEnd] = useState(320);

  useLayoutEffect(() => {
    const measure = () => setHeroEnd(Math.round(hero.current.offsetTop + hero.current.offsetHeight));
    const watcher = new ResizeObserver(measure);
    watcher.observe(hero.current);
    measure();
    return () => watcher.disconnect();
  }, []);

  const [all, setAll] = useState(false);
  useEffect(() => setAll(false), [text]);
  const { first, rest, vague } = useMemo(() => sift(found.hits), [found]);
  const answers = useMemo(() => (all ? [...first, ...rest] : first), [all, first, rest]);
  const hits = useMemo(() => (asking && answers.length ? new Map(answers.map((hit, i) => [hit.memory.id, i + 1])) : null), [asking, answers]);
  const right = selected ? 588 : 0;
  const insets = phone
    ? asking
      ? { top: 14, bottom: 6 }
      : { top: heroEnd, bottom: 14 }
    : asking
      ? { left: 540, top: 10, right: right + 10, bottom: 10 }
      : { top: heroEnd, right, bottom: 22 };
  const focus = hits
    ? { key: `hits ${[...hits.keys()].join()} ${JSON.stringify(insets)}`, ids: [...hits.keys()], closest: 1.45 }
    : { key: `all ${space} ${JSON.stringify(insets)}` };

  return html`<main class="start">
    <section class="stage" data-asking=${asking}>
      <${MapCanvas} glance label="Map of your memories" view=${{ hits, space: hits ? null : space, selected: pointed ?? selected, insets, threads: true }}
        focus=${focus} onPick=${(id, idea) => id && (idea ? writable && store.compose({ idea: store.get().ideas.get(id) }) : store.openMemory(id))} onLand=${(land) => store.set({ space: land })} />
      <div class="hero" ref=${hero}>
        <h1><span>${greeting()}.</span> ${space ? html`I remember ${count(shown.length, 'thing')} about <em>${space.replace(/^\w+:/, '')}</em>.` : `I remember ${count(shown.length, 'thing')}.`}</h1>
        <${AskBox} text=${text} asking=${asking} busy=${found.busy} writable=${writable} />
        ${!asking && html`<${Openers} memories=${shown} />`}
      </div>
      ${asking && html`<${Answers} found=${found} hits=${answers} vague=${vague} rest=${all ? 0 : rest.length} onMore=${() => setAll(true)} text=${text} onPoint=${setPointed}>
        ${writable && found.settled && !/[?؟]\s*$/.test(text) && html`<button type="button" class="aside-btn" onClick=${() => store.compose({ text: text.trim() })}><${Icon} name="plus" size=${16} /> Remember <q>${clip(text.trim(), 60)}</q></button>`}
      <//>`}
      ${!asking && used && html`<p class="just-used"><i></i>Your apps just used <button type="button" class="inline" onClick=${() => store.openMemory(used.ids[0])}>${clip(store.get().byId.get(used.ids[0])?.title ?? 'a memory', 44)}</button>${used.ids.length > 1 && ` and ${used.ids.length - 1} more`}, ${ago(used.at)}</p>`}
    </section>
    ${!asking && html`<${Below} />`}
  </main>`;
}

function AskBox({ text, asking, busy, writable }) {
  const store = useMemoryStore();
  const field = useRef(null);
  const clear = () => {
    store.set({ ask: '' });
    field.current.focus();
  };
  return html`<form class="ask" role="search" data-busy=${busy} onSubmit=${(e) => { e.preventDefault(); store.ask(field.current.value); }}>
    <span class="ask-moon"><${Icon} name="search" size=${20} /></span>
    <input ref=${field} type="text" dir="auto" value=${text} placeholder="Ask me anything you told your apps" aria-label="Ask your memory" autocomplete="off" enterkeyhint="search"
      onInput=${(e) => store.set({ ask: e.currentTarget.value })}
      onKeyDown=${(e) => {
        if (e.key === 'Escape' && text) { e.preventDefault(); clear(); }
        if (e.key === 'Enter' && modKey(e) && writable && text.trim()) { e.preventDefault(); store.compose({ text: text.trim() }); }
      }} />
    ${asking ? html`<${IconButton} name="close" label="Clear" onClick=${clear} />` : html`<${Keys} keys="mod K" />`}
  </form>`;
}

const ROW = 92;

function Openers({ memories }) {
  const store = useMemoryStore();
  const topics = useMemo(() => {
    const shelves = new Map();
    for (const m of memories) if (m.shelf) shelves.set(m.shelf, (shelves.get(m.shelf) ?? 0) + 1);
    const names = [...shelves].filter(([, n]) => n > 1).sort((a, b) => b[1] - a[1]).map(([name]) => name);
    const rest = [...memories].sort((a, b) => b.pinned - a.pinned || b.created_at - a.created_at).map((m) => m.label);
    let room = ROW;
    return [...new Set([...names, ...rest])].filter((name) => name.length < 36 && !name.endsWith('…')).slice(0, 4).filter((name) => (room -= name.length) >= 0);
  }, [memories]);
  return html`<div class="openers">${topics.map((topic) => html`<button type="button" dir="auto" onClick=${() => store.ask(topic)}>${topic}</button>`)}</div>`;
}

function Below() {
  const store = useMemoryStore();
  const asked = useMemory(questions);
  const latest = useMemory(shownMemories);
  const newest = useMemo(() => [...latest].sort((a, b) => b.created_at - a.created_at).slice(0, asked.length ? 7 : 6), [latest, asked.length]);
  const seeAll = (e) => {
    if (store.routing !== 'hash') {
      e.preventDefault();
      store.go('memories');
    }
  };
  return html`<section class="below" data-two=${asked.length > 0}>
    ${asked.length > 0 && html`<div><h2>${asked.length === 1 ? 'One question for you' : `${asked.length} questions for you`}</h2><${Asked} list=${asked} /></div>`}
    <div><h2>Latest <a href=${store.linkTo('memories')} onClick=${seeAll}>See all <${Icon} name="right" size=${15} /></a></h2>
      <div class="rows">${newest.map((memory) => html`<${MemoryRow} key=${memory.id} memory=${memory} />`)}</div></div>
  </section>`;
}

export function Asked({ list }) {
  const store = useMemoryStore();
  const writable = useMemory(canWrite);
  const [question] = list;
  const hue = useMemory((s) => s.hues[question.space]);
  const later = () => store.set((s) => ({ later: new Set([...s.later, question.key]) }));
  const Kind = { conflict: Conflict, rule: Rule, fading: Fading }[question.kind];
  return html`<div class="pile" data-more=${Math.min(2, list.length - 1)}>
    <article class="question" key=${question.key} data-hue=${hue}>
      <${SpaceTag} space=${question.space} />
      <${Kind} question=${question} writable=${writable} />
      ${list.length > 1 && html`<button type="button" class="btn quiet small later" onClick=${later}>Later</button>`}
    </article>
  </div>`;
}

function Conflict({ question: { conflict }, writable }) {
  const store = useMemoryStore();
  const sides = useMemo(() => {
    const texts = conflict.contenders.map((side) => clip(oneLine(toText(side.value)), 280));
    return conflict.contenders.map((side, i) => ({ ...side, runs: compared(texts, i) }));
  }, [conflict]);
  return html`<h3>Which one is true?</h3>
    <p>I was told ${sides.length === 2 ? 'two' : 'several'} different things.</p>
    <div class="sides">${sides.map((side) => html`
      <button type="button" key=${side.claim_id} disabled=${!writable} onClick=${() => store.actions.resolve(conflict, side.claim_id)}>
        <span class="side-say" dir="auto">${side.runs.map((run) => (run.hit ? html`<mark>${run.v}</mark>` : run.v))}</span>
        <small>${trust(side.authority)}, ${shortDate(side.valid_from)}</small>
        <span class="pick"><${Icon} name="check" size=${15} /> This one</span>
      </button>`)}</div>`;
}

function compared(texts, i) {
  const [mine] = differences(texts[i], texts[i ? 0 : 1]);
  const changed = mine.reduce((sum, run) => sum + (run.hit ? run.v.length : 0), 0);
  return changed < texts[i].length * 0.75 ? mine : [{ v: texts[i], hit: false }];
}

function Rule({ question: { rule }, writable }) {
  const store = useMemoryStore();
  return html`<h3>Should your apps always do this?</h3>
    <blockquote dir="auto">${rule.rule}</blockquote>
    ${rule.wrong && html`<p dir="auto">What went wrong: ${rule.wrong}</p>`}
    ${rule.said && html`<p dir="auto">You said: “${rule.said}”</p>`}
    ${writable && html`<div class="answers-row"><button type="button" class="btn" onClick=${() => store.actions.keepRule(rule)}>Always</button>
      <button type="button" class="btn line" onClick=${() => store.actions.dropRule(rule)}>No, drop it</button></div>`}`;
}

function Fading({ question: { memory }, writable }) {
  const store = useMemoryStore();
  return html`<h3>Still worth keeping?</h3>
    <button type="button" class="faded" onClick=${() => store.openMemory(memory.id)}>
      <${Moon} strength=${memory.strength} size=${30} /><span><b dir="auto">${memory.title}</b>${!memory.statement && html`<span dir="auto">${oneLine(memory.text.slice(0, 200))}</span>`}</span></button>
    <p>${memory.last_recalled_at ? `Last used ${ago(memory.last_recalled_at)}.` : 'No app has used it since it was saved.'} ${clarity(memory.strength)}.</p>
    ${writable && html`<div class="answers-row"><button type="button" class="btn" onClick=${() => store.actions.boost(memory)}>Keep it</button>
      <button type="button" class="btn line" onClick=${() => store.actions.forget(memory)}>Let it go</button></div>`}`;
}

function Empty({ writable }) {
  const store = useMemoryStore();
  return html`<main class="empty-start">
    <${Shore} />
    <h1><span>${greeting()}.</span> I don’t know anything yet.</h1>
    <p>Tell me something, or connect an app and I will remember what matters while you work.</p>
    ${writable && html`<button type="button" class="btn" onClick=${() => store.compose()}><${Icon} name="plus" size=${17} /> Tell me something</button>`}
    <h2>Connect your apps</h2>
    <${Connect} plain />
    <p class="then">Then open a new chat there and tell it something. It shows up here.</p>
    <${ModelsOffer} />
  </main>`;
}
