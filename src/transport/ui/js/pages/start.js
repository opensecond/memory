// Home: one question box over the map. Asking turns the map to the answers.

import { html, useEffect, useLayoutEffect, useMemo, useRef, useState } from '../../vendor/preact-htm.js';
import { boost, count, dropRule, forget, keepRule, resolve } from '../actions.js';
import { toText } from '../lib/markdown.js';
import { ago, greeting, shortDate } from '../lib/time.js';
import { clip, oneLine, trust } from '../lib/titles.js';
import { differences } from '../lib/words.js';
import { ask, canWrite, get, go, linkTo, openMemory, questions, set, shownMemories, use } from '../state.js';
import { Answers, sift, useRecall } from '../ui/answers.js';
import { clarity, Icon, IconButton, Keys, modKey, Moon, PHONE, SpaceTag, useMedia } from '../ui/bits.js';
import { MemoryRow } from '../ui/card.js';
import { compose } from '../ui/composer.js';
import { MapCanvas } from '../ui/map.js';
import { Connect } from './room.js';

export function Start() {
  const { memories, space, text, writable } = use((s) => ({ memories: s.memories, space: s.space, text: s.ask, writable: canWrite(s) }));
  if (!memories.length) return html`<${Empty} writable=${writable} />`;
  return html`<${Known} space=${space} text=${text} writable=${writable} />`;
}

function Known({ space, text, writable }) {
  const phone = useMedia(PHONE);
  const { used, selected } = use((s) => ({ used: s.used, selected: s.route.open }));
  const shown = use(shownMemories);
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
  const insets = phone ? (asking ? { top: 14, bottom: 6 } : { top: heroEnd, bottom: 14 }) : asking ? { left: 540, top: 10, right: right + 10, bottom: 10 } : { top: heroEnd, right, bottom: 22 };
  const focus = hits
    ? { key: `hits ${[...hits.keys()].join()} ${JSON.stringify(insets)}`, ids: [...hits.keys()], closest: 1.45 }
    : { key: `all ${space} ${JSON.stringify(insets)}` };

  return html`<main class="start">
    <section class="stage" data-asking=${asking}>
      <${MapCanvas} glance label="Map of your memories" view=${{ hits, space: hits ? null : space, selected: pointed ?? selected, insets, threads: true }}
        focus=${focus} onPick=${(id, idea) => id && (idea ? writable && compose({ idea: get().ideas.get(id) }) : openMemory(id))} onLand=${(land) => set({ space: land })} />
      <div class="hero" ref=${hero}>
        <h1><span>${greeting()}.</span> ${space ? html`I remember ${count(shown.length, 'thing')} about <em>${space.replace(/^\w+:/, '')}</em>.` : `I remember ${count(shown.length, 'thing')}.`}</h1>
        <${AskBox} text=${text} asking=${asking} busy=${found.busy} writable=${writable} />
        ${!asking && html`<${Openers} memories=${shown} />`}
      </div>
      ${asking && html`<${Answers} found=${found} hits=${answers} vague=${vague} rest=${all ? 0 : rest.length} onMore=${() => setAll(true)} text=${text} onPoint=${setPointed}>
        ${writable && found.settled && !/[?؟]\s*$/.test(text) && html`<button type="button" class="aside-btn" onClick=${() => compose({ text: text.trim() })}><${Icon} name="plus" size=${16} /> Remember <q>${clip(text.trim(), 60)}</q></button>`}
      <//>`}
      ${!asking && used && html`<p class="just-used"><i></i>Your apps just used <button type="button" class="inline" onClick=${() => openMemory(used.ids[0])}>${clip(get().byId.get(used.ids[0])?.title ?? 'a memory', 44)}</button>${used.ids.length > 1 && ` and ${used.ids.length - 1} more`}, ${ago(used.at)}</p>`}
    </section>
    ${!asking && html`<${Below} />`}
  </main>`;
}

function AskBox({ text, asking, busy, writable }) {
  const field = useRef(null);
  const clear = () => {
    set({ ask: '' });
    field.current.focus();
  };
  return html`<form class="ask" role="search" data-busy=${busy} onSubmit=${(e) => { e.preventDefault(); ask(field.current.value); }}>
    <span class="ask-moon"><${Icon} name="search" size=${20} /></span>
    <input ref=${field} type="text" dir="auto" value=${text} placeholder="Ask me anything you told your apps" aria-label="Ask your memory" autocomplete="off" enterkeyhint="search"
      onInput=${(e) => set({ ask: e.currentTarget.value })}
      onKeyDown=${(e) => {
        if (e.key === 'Escape' && text) { e.preventDefault(); clear(); }
        if (e.key === 'Enter' && modKey(e) && writable && text.trim()) { e.preventDefault(); compose({ text: text.trim() }); }
      }} />
    ${asking ? html`<${IconButton} name="close" label="Clear" onClick=${clear} />` : html`<${Keys} keys="mod K" />`}
  </form>`;
}

/** A few real topics to start from, so nobody faces an empty box. */
function Openers({ memories }) {
  const topics = useMemo(() => {
    const shelves = new Map();
    for (const m of memories) if (m.shelf) shelves.set(m.shelf, (shelves.get(m.shelf) ?? 0) + 1);
    const names = [...shelves].filter(([, n]) => n > 1).sort((a, b) => b[1] - a[1]).map(([name]) => name);
    const rest = [...memories].sort((a, b) => b.pinned - a.pinned || b.created_at - a.created_at).map((m) => m.label);
    return [...new Set([...names, ...rest])].filter((name) => name.length < 36 && !name.endsWith('…')).slice(0, 4);
  }, [memories]);
  return html`<div class="openers">${topics.map((topic) => html`<button type="button" dir="auto" onClick=${() => ask(topic)}>${topic}</button>`)}</div>`;
}

// ---- below the map ----

function Below() {
  const asked = use(questions);
  const latest = use(shownMemories);
  const newest = useMemo(() => [...latest].sort((a, b) => b.created_at - a.created_at).slice(0, asked.length ? 7 : 6), [latest, asked.length]);
  return html`<section class="below" data-two=${asked.length > 0}>
    ${asked.length > 0 && html`<div><h2>${asked.length === 1 ? 'One question for you' : `${asked.length} questions for you`}</h2><${Asked} list=${asked} /></div>`}
    <div><h2>Latest <a href=${linkTo('memories')}>See all <${Icon} name="right" size=${15} /></a></h2>
      <div class="rows">${newest.map((memory) => html`<${MemoryRow} key=${memory.id} memory=${memory} />`)}</div></div>
  </section>`;
}

/** One question at a time, the rest waiting behind it. */
function Asked({ list }) {
  const writable = use(canWrite);
  const [question] = list;
  const later = () => set((s) => ({ later: new Set([...s.later, question.key]) }));
  const Kind = { conflict: Conflict, rule: Rule, fading: Fading }[question.kind];
  return html`<div class="pile" data-more=${Math.min(2, list.length - 1)}>
    <article class="question" key=${question.key} data-hue=${get().hues[question.space]}>
      <${SpaceTag} space=${question.space} />
      <${Kind} question=${question} writable=${writable} />
      ${list.length > 1 && html`<button type="button" class="btn quiet small later" onClick=${later}>Later</button>`}
    </article>
  </div>`;
}

function Conflict({ question: { conflict }, writable }) {
  const sides = useMemo(() => {
    const texts = conflict.contenders.map((side) => clip(oneLine(toText(side.value)), 280));
    return conflict.contenders.map((side, i) => ({ ...side, runs: compared(texts, i) }));
  }, [conflict]);
  return html`<h3>Which one is true?</h3>
    <p>I was told ${sides.length === 2 ? 'two' : 'several'} different things.</p>
    <div class="sides">${sides.map((side) => html`
      <button type="button" key=${side.claim_id} disabled=${!writable} onClick=${() => resolve(conflict, side.claim_id)}>
        <span class="side-say" dir="auto">${side.runs.map((run) => (run.hit ? html`<mark>${run.v}</mark>` : run.v))}</span>
        <small>${trust(side.authority)}, ${shortDate(side.valid_from)}</small>
        <span class="pick"><${Icon} name="check" size=${15} /> This one</span>
      </button>`)}</div>`;
}

/** One side's text with the words that make the difference marked, unless nearly all of them do. */
function compared(texts, i) {
  const [mine] = differences(texts[i], texts[i ? 0 : 1]);
  const changed = mine.reduce((sum, run) => sum + (run.hit ? run.v.length : 0), 0);
  return changed < texts[i].length * 0.75 ? mine : [{ v: texts[i], hit: false }];
}

function Rule({ question: { rule }, writable }) {
  return html`<h3>Should your apps always do this?</h3>
    <blockquote dir="auto">${rule.rule}</blockquote>
    ${rule.wrong && html`<p dir="auto">What went wrong: ${rule.wrong}</p>`}
    ${rule.said && html`<p dir="auto">You said: “${rule.said}”</p>`}
    ${writable && html`<div class="answers-row"><button type="button" class="btn" onClick=${() => keepRule(rule)}>Always</button>
      <button type="button" class="btn line" onClick=${() => dropRule(rule)}>No, drop it</button></div>`}`;
}

function Fading({ question: { memory }, writable }) {
  return html`<h3>Still worth keeping?</h3>
    <button type="button" class="faded" onClick=${() => openMemory(memory.id)}>
      <${Moon} strength=${memory.strength} size=${30} /><span><b dir="auto">${memory.title}</b>${!memory.statement && html`<span dir="auto">${oneLine(memory.text.slice(0, 200))}</span>`}</span></button>
    <p>${memory.last_recalled_at ? `Last used ${ago(memory.last_recalled_at)}.` : 'No app has used it since it was saved.'} ${clarity(memory.strength)}.</p>
    ${writable && html`<div class="answers-row"><button type="button" class="btn" onClick=${() => boost(memory)}>Keep it</button>
      <button type="button" class="btn line" onClick=${() => forget(memory)}>Let it go</button></div>`}`;
}

// ---- the first visit ----

function Empty({ writable }) {
  return html`<main class="empty-start">
    <${Shore} />
    <h1><span>${greeting()}.</span> I don’t know anything yet.</h1>
    <p>Tell me something, or connect an app and I will remember what matters while you work.</p>
    ${writable && html`<button type="button" class="btn" onClick=${() => compose()}><${Icon} name="plus" size=${17} /> Tell me something</button>`}
    <${Connect} plain />
  </main>`;
}

/** An empty island, waiting for its first memory. */
const Shore = () => html`<svg class="shore" viewBox="0 0 360 170" aria-hidden="true" fill="none">
  <path d="M42 92c-4-34 38-66 92-70 60-5 92-8 138 12 42 18 62 48 40 78-24 34-88 42-150 40C96 150 47 134 42 92z" fill="var(--h0)" fill-opacity=".09" stroke="var(--h0)" stroke-opacity=".55" />
  <path d="M92 90c0-24 34-40 78-42 52-2 92 8 92 36s-44 40-92 40c-44 0-78-10-78-34z" fill="var(--h0)" fill-opacity=".07" stroke="var(--h0)" stroke-opacity=".4" />
  <path d="M142 86c4-14 24-20 46-18 20 2 32 10 28 22s-24 16-44 14-34-6-30-18z" fill="var(--h0)" fill-opacity=".08" stroke="var(--h0)" stroke-opacity=".35" />
  <circle cx="180" cy="86" r="7" stroke="var(--ink)" stroke-opacity=".5" stroke-dasharray="3 3" />
</svg>`;
