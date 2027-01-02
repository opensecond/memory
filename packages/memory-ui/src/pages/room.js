// Settings: connecting apps, how the memory thinks, and what changed.

import { canWrite } from '@opensecond/memory-client';
import { clock, dayHeading, fullDate, humanise, plainTitle } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useMemo, useState } from '../vendor/preact-htm.js';
import { Icon, SpaceTag } from '../components/bits.js';
import { ModelsHealthPanel, noModelsYet } from '../components/models.js';

const TABS = [
  { page: 'connect', icon: 'plug', label: 'Connect', title: 'Connect your apps' },
  { page: 'engine', icon: 'engine', label: 'How it thinks', title: 'How it thinks' },
  { page: 'history', icon: 'clock', label: 'What changed', title: 'What changed' },
];

export function Room() {
  const store = useMemoryStore();
  const page = useMemory((s) => s.route.page);
  const Part = { connect: Connect, engine: Engine, history: Changes }[page] ?? Connect;
  const nav = (target) => (e) => {
    if (store.routing !== 'hash') {
      e.preventDefault();
      store.go(target);
    }
  };
  return html`<main class="page room">
    <nav aria-label="Settings">${TABS.map((tab) => html`<a href=${store.linkTo(tab.page)} onClick=${nav(tab.page)} aria-current=${tab.page === page ? 'page' : undefined}><${Icon} name=${tab.icon} />${tab.label}</a>`)}</nav>
    <div><h1>${TABS.find((tab) => tab.page === page)?.title ?? 'Settings'}</h1><${Part} /></div>
  </main>`;
}

export function Connect({ plain = false }) {
  const store = useMemoryStore();
  const [setup, setSetup] = useState(null);
  const [app, setApp] = useState(0);
  const { auth, modelsHealth } = useMemory((s) => ({ auth: s.auth, modelsHealth: s.modelsHealth }));
  useEffect(() => { store.client.setup().then(setSetup, () => {}); }, [store]);
  if (!setup) return null;
  const client = setup.clients[app];
  const [where, command] = client.hint.replace(/\.$/, '').split('. Or run: ');
  const byHand = html`<div class="step-card"><p>${where.split(/(~?[/.][\w./-]+|"[^"]+")/).map((part, i) => (i % 2 ? html`<code>${part.replace(/"/g, '')}</code>` : part))}</p><${Code} text=${client.snippet.trim()} /></div>`;
  return html`<div class="connect">
    ${!plain && html`<p class="lead">Every app you connect shares this one memory. What one learns, the others know.</p>`}
    <div class="apps" role="tablist" aria-label="App">${setup.clients.map((c, i) => html`
      <button type="button" role="tab" aria-selected=${i === app} onClick=${() => setApp(i)}>${c.label}</button>`)}</div>
    <div class="snippet" role="tabpanel" aria-label=${client.label}>
      ${command && html`<div class="step-card"><p>Run this in your terminal</p><${Code} text=${command} /></div>`}
      ${command ? html`<details class="by-hand" key=${client.id}><summary>Or add it by hand <${Icon} name="down" size=${15} /></summary>${byHand}</details>` : byHand}
      ${auth && !setup.command && html`<p class="fine">Set <code>OPENSECOND_MEMORY_TOKEN</code> to this memory’s token before you start the app.</p>`}
    </div>
    ${!plain && html`<div class="address"><span>${setup.command ? 'Any other app that speaks MCP can start this as a stdio server' : 'Any other app that speaks MCP can use this address'}</span><${Code} text=${setup.command ?? setup.mcp_url} /></div>`}
    ${!plain && modelsHealth && !modelsHealth.all_ready && !noModelsYet(modelsHealth) && html`<${ModelsHealthPanel} compact title="Local models" />`}
  </div>`;
}

function Code({ text }) {
  const store = useMemoryStore();
  const [done, setDone] = useState(false);
  const take = async () => {
    if (!(await store.actions.copy(text))) return;
    setDone(true);
    setTimeout(() => setDone(false), 1600);
  };
  // A long command wraps between its words, never inside "--space".
  const lines = text.includes('\n') ? text : text.split(/( +)/).map((word) => (word.trim() ? html`<span>${word}</span>` : word));
  return html`<div class="code"><pre tabindex="0">${lines}</pre>
    <button type="button" class="btn small" onClick=${take}><${Icon} name=${done ? 'check' : 'copy'} size=${15} />${done ? 'Copied' : 'Copy'}</button></div>`;
}

const STAGES = [
  {
    title: 'Finding',
    parts: {
      fts5: ['Your words', 'Finds memories that use the words you asked with.'],
      okapi_bm25: ['The whole text', 'Reads every memory to the end, not only its opening.'],
      vector: ['Meaning', 'Finds memories that say the same thing in other words.'],
      consolidation: ['Digests & model', 'Compiles episodic digests and living rollups via the local cognitive memory model.'],
    },
  },
  {
    title: 'Following links',
    parts: {
      concept_graph: ['Your links', 'Follows the links you and your apps drew between memories.'],
      entity_graph: ['Shared names', 'Connects memories that mention the same people, projects or tools.'],
      iterative_bridge: ['Two steps', 'Uses the first thing it finds to look for the second.'],
    },
  },
  {
    title: 'Deciding',
    parts: {
      adaptive_hybrid: ['Weighing', 'Puts all findings in one order and favours memories that are fresh.'],
      passthrough: ['Second look', 'Keeps the first order as it is.'],
      threshold_gate: ['Knowing when to stay quiet', 'Returns nothing when nothing really fits.'],
    },
  },
];

const MODES = [
  ['active', 'On'],
  ['shadow', 'Watch'],
  ['off', 'Off'],
];

export function Engine() {
  const store = useMemoryStore();
  const { writable, health } = useMemory((s) => ({ writable: canWrite(s), health: s.health }));
  const [manifest, setManifest] = useState(null);
  const [utility, setUtility] = useState(null);
  useEffect(() => {
    store.client.modules().then((res) => {
      setManifest(res.manifest);
      if (res.utility) setUtility(res.utility);
    }, () => {});
  }, [store]);
  const stages = useMemo(() => manifest && arrange(manifest), [manifest]);
  if (!stages || !health) return null;
  const change = async (id, mode) => {
    const next = await store.actions.setMode(id, mode);
    if (next) setManifest(next);
  };
  return html`<div class="engine">
    <p class="lead">A question passes through these parts. <b>Watch</b> lets a part run and be measured without changing any answer.</p>
    <${ModelsHealthPanel} title="Local models" />
    ${utility && html`<section class="utility-summary"><h2>Recall utility</h2>
      <div class="part">
        <div>
          <b>Closed-loop feedback</b>
          <p>${utility.total_feedback > 0
            ? `Hit rate ${(utility.hit_rate * 100).toFixed(1)}% · Utility ratio ${(utility.utility_ratio * 100).toFixed(1)}% (${utility.helpful_count} helpful, ${utility.unused_count} unused, ${utility.wrong_count} wrong, ${utility.outdated_count} outdated)`
            : 'No recall feedback recorded yet. Agents report helpful, unused, wrong, or outdated recalls via memory_feedback.'}</p>
        </div>
      </div>
    </section>`}
    ${stages.map((stage) => html`<section key=${stage.title}><h2>${stage.title}</h2>
      ${stage.parts.map((part) => html`<div class="part" key=${part.id} data-mode=${part.mode}>
        <div><b>${part.name}</b><p>${part.id === 'vector' && !health.embeddings_enabled ? 'Needs a meaning model. ' : ''}${part.about}</p><code title=${part.detail}>${part.id}</code></div>
        <div class="seg" role="group" aria-label=${part.name}>${MODES.map(([mode, label]) => html`
          <button type="button" key=${mode} aria-pressed=${part.mode === mode} disabled=${!writable} onClick=${() => part.mode !== mode && change(part.id, mode)}>${label}</button>`)}</div>
      </div>`)}</section>`)}
    <p class="fine">Changes last until the service restarts.</p>
  </div>`;
}

function arrange(manifest) {
  const { ingest_stages: ingest, primary_retrievers: primary, expansion_retrievers: expansion, fusion, reranker, abstention_gate: gate } = manifest;
  const place = [[ingest, 0], [primary, 0], [expansion, 1], [[fusion, reranker, gate].filter(Boolean), 2]];
  const found = new Map();
  for (const [modules, stage] of place) for (const module of modules ?? []) found.set(module.id, { ...module, stage });
  const stages = STAGES.map((stage) => ({ title: stage.title, parts: [] }));
  STAGES.forEach((stage, at) => {
    for (const [id, [name, about]] of Object.entries(stage.parts)) {
      const module = found.get(id);
      if (!module) continue;
      stages[at].parts.push({ id, name, about, mode: module.mode, detail: module.description });
      found.delete(id);
    }
  });
  for (const module of found.values()) stages[module.stage].parts.push({ id: module.id, name: humanise(module.id), about: module.description, mode: module.mode, detail: module.description });
  return stages.filter((stage) => stage.parts.length);
}

const SAID = {
  expanded: ['plus', 'Learned'],
  reinforced: ['check', 'Heard again'],
  superseded: ['up', 'Updated'],
  contested: ['scale', 'Heard two different things'],
  conflict_resolved: ['check', 'Settled'],
  rejected_by_entrenchment: ['lock', 'Kept your version'],
  held: ['clock', 'Set aside'],
  retracted: ['bin', 'Forgotten'],
  expired: ['clock', 'Ran out'],
};

export function Changes() {
  const store = useMemoryStore();
  const { space, memories, byId } = useMemory((s) => ({ space: s.space, memories: s.memories, byId: s.byId }));
  const [history, setHistory] = useState(null);
  useEffect(() => {
    store.client.history({ space: space ?? '*', limit: 300 }).then((res) => setHistory(res.history ?? res.entries ?? []), () => setHistory([]));
  }, [store, space, memories]);
  const days = useMemo(() => {
    const groups = new Map();
    for (const entry of history ?? []) {
      const day = dayHeading(entry.at_secs);
      if (!groups.has(day)) groups.set(day, []);
      groups.get(day).push(entry);
    }
    return [...groups];
  }, [history]);
  if (!history) return null;
  if (!days.length) return html`<div class="nothing"><h2>Nothing has changed yet</h2></div>`;
  return html`<div class="changes">
    <p class="lead">Every time something was learned, corrected or forgotten.</p>
    ${days.map(([day, entries]) => html`<section key=${day}><h2>${day}</h2><ol>${entries.map((entry) => {
      const [icon, said] = SAID[entry.outcome] ?? ['clock', humanise(entry.outcome)];
      const memory = byId.get(entry.fact_id);
      return html`<li key=${entry.receipt_id} title=${entry.reason}>
        <span class="change-icon" data-outcome=${entry.outcome}><${Icon} name=${icon} size=${15} /></span>
        <span class="change-what"><b>${said}</b> ${memory
          ? html`<button type="button" class="inline" dir="auto" onClick=${() => store.openMemory(memory.id)}>${memory.title}</button>`
          : html`<span class="gone" dir="auto">${plainTitle(entry.title ?? '')}</span>`}</span>
        <${SpaceTag} space=${entry.space} /><time title=${fullDate(entry.at_secs)}>${clock(entry.at_secs)}</time></li>`;
    })}</ol></section>`)}
  </div>`;
}
