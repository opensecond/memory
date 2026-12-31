// Writing something down: one box, one Space, one button. While you type it checks whether you
// already said something like it.

import { homeSpace } from '@opensecond/memory-client';
import { alike, clip, indexOf, splitText } from '@opensecond/memory-client/lib';
import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useLayoutEffect, useMemo, useRef, useState } from '../vendor/preact-htm.js';
import { Icon, IconButton, Keys, Modal, modKey, SpaceTag, useGrow } from './bits.js';
import { SpacePicker } from './spaces.js';

export function Composer() {
  const draft = useMemory((s) => s.composer);
  return draft && html`<${Sheet} draft=${draft} />`;
}

export function ComposerInline({ defaultSpace = null, initialText = '', initialKind = 'memory', onSaved = null, onClose = null }) {
  return html`<${Sheet} draft=${{ text: initialText, kind: initialKind, space: defaultSpace, idea: null }} inline onSaved=${onSaved} onCloseOverride=${onClose} />`;
}

function Sheet({ draft, inline = false, onSaved = null, onCloseOverride = null }) {
  const store = useMemoryStore();
  const close = () => {
    if (onCloseOverride) onCloseOverride();
    else store.set({ composer: null });
  };
  const { idea } = draft;
  const health = useMemory((s) => s.health);
  const [text, setText] = useState(draft.text ?? '');
  const [kind, setKind] = useState(draft.kind ?? 'memory');
  const [space, setSpace] = useState(idea?.space ?? draft.space ?? homeSpace(store.get()));
  const [picked, setPicked] = useState(Boolean(idea ?? draft.space ?? store.get().space));
  const pick = (next) => {
    setPicked(true);
    setSpace(next);
  };
  const [plan, setPlan] = useState('one');
  const [busy, setBusy] = useState(false);
  const field = useRef(null);
  useGrow(field, text);
  useLayoutEffect(() => field.current?.setSelectionRange(text.length, text.length), []);

  const memory = kind === 'memory';
  const parts = useMemo(() => (memory && !idea ? splitText(text) : []), [text, memory]);
  const { match, elsewhere } = useClosest(memory && !idea ? text : '', space);
  const chosen = (plan === 'many' && parts.length < 2) || (plan === 'replace' && !match) ? 'one' : plan;
  const ready = text.trim().length > 1 && !busy;

  const save = async () => {
    if (!ready) return;
    setBusy(true);
    const a = store.actions;
    const done = await (kind === 'rule' ? a.addRule({ space, text, standing: true })
      : idea ? a.fulfil({ idea, text })
      : chosen === 'replace' ? a.revise(match.memory, text)
      : chosen === 'many' ? a.rememberAll({ space, parts })
      : chosen === 'distil' ? a.distil({ space, text })
      : a.remember({ space, text }));
    if (done) {
      onSaved?.(done);
      if (inline) {
        setText('');
        setBusy(false);
      } else {
        close();
      }
    } else {
      setBusy(false);
    }
  };

  const form = html`<form onSubmit=${(e) => { e.preventDefault(); save(); }} onKeyDown=${(e) => { if (e.key === 'Enter' && modKey(e)) { e.preventDefault(); save(); } }}>
      <header>
        ${idea
          ? html`<b dir="auto">${idea.title}</b>`
          : html`<div class="seg" role="group" aria-label="Kind">
              <button type="button" aria-pressed=${memory} onClick=${() => setKind('memory')}>Memory</button>
              <button type="button" aria-pressed=${!memory} onClick=${() => setKind('rule')}>Rule</button>
            </div>`}
        ${(!inline || onCloseOverride) && html`<${IconButton} name="close" label="Close" onClick=${close} />`}
      </header>
      <textarea ref=${field} dir="auto" autofocus=${!inline} rows="3" value=${text} onInput=${(e) => setText(e.currentTarget.value)}
        aria-label=${memory ? 'What to remember' : 'The rule'}
        placeholder=${memory ? 'What should I remember?' : 'What should your apps always do?'}></textarea>
      ${match && html`<${Known} match=${match} plan=${chosen} setPlan=${setPlan} onOpen=${close} />`}
      ${parts.length > 1 && html`<${Parts} parts=${parts} plan=${chosen} setPlan=${setPlan} model=${health?.extractor_enabled} />`}
      <footer>
        ${idea ? html`<span></span>` : html`<${SpacePicker} value=${space} onPick=${pick} />`}
        ${elsewhere && !picked && html`<button type="button" class="elsewhere" onClick=${() => pick(elsewhere)}>Save in <${SpaceTag} space=${elsewhere} /> instead?</button>`}
        <span class="grow"></span>
        <button type="submit" class="btn" disabled=${!ready}>
          ${chosen === 'replace' ? 'Replace' : chosen === 'many' ? `Remember all ${parts.length}` : memory ? 'Remember' : 'Add rule'} <${Keys} keys="mod enter" />
        </button>
      </footer>
    </form>`;

  if (inline) return html`<div class="composer osm-widget-panel">${form}</div>`;
  return html`<${Modal} cls="composer" label=${idea ? `Write down ${idea.title}` : 'Remember something'} onClose=${close}>${form}<//>`;
}

/**
 * Finds a memory that already says this, by its words right away and by meaning a moment later, and
 * the Space where most of what is close to it lives.
 */
function useClosest(text, space) {
  const store = useMemoryStore();
  const { memories, byId } = useMemory((s) => ({ memories: s.memories, byId: s.byId }));
  const [hits, setHits] = useState([]);
  const worth = text.trim().length >= 12;

  const twin = useMemo(() => {
    if (!worth) return null;
    const words = indexOf(text).title;
    let best = null;
    for (const memory of memories) {
      if (memory.space !== space) continue;
      const value = alike(words, memory.said);
      if (value > (best?.value ?? 0.5)) best = { memory, value };
    }
    return best;
  }, [text, space, memories]);

  useEffect(() => {
    if (!worth) {
      setHits([]);
      return undefined;
    }
    const stop = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const found = await store.client.recall(
          { query: text.trim().slice(0, 600), space: '*', limit: 6, reinforce: false },
          { signal: stop.signal },
        );
        setHits(found.hits);
      } catch {
        // Only a hint: without it the text is simply treated as new.
      }
    }, 420);
    return () => {
      clearTimeout(timer);
      stop.abort();
    };
  }, [store, text]);

  const elsewhere = belongsIn(hits);
  const near = byId.get(hits.find((hit) => hit.fact.space === space && hit.embedding_score >= SAME)?.fact.id);
  return { match: twin ?? (near ? { memory: near, value: 0 } : null), elsewhere: elsewhere === space ? null : elsewhere };
}

const SAME = 0.74; // Closer in meaning than this, two texts say the same thing.

/** The Space that holds most of what recall found, when there is a clear one. */
function belongsIn(hits) {
  const shares = new Map();
  let all = 0;
  for (const { fact, score } of hits) {
    shares.set(fact.space, (shares.get(fact.space) ?? 0) + score * score);
    all += score * score;
  }
  const [space, share] = [...shares].sort((a, b) => b[1] - a[1])[0] ?? [];
  return share > all * 0.6 && hits[0].score > 0.5 ? space : null;
}

function Known({ match, plan, setPlan, onOpen }) {
  const store = useMemoryStore();
  const { memory, value } = match;
  return html`<div class="known">
    <p><${Icon} name=${value > 0.9 ? 'check' : 'link'} size=${16} />
      <span>${value > 0.9 ? 'I already know this:' : 'You told me something close:'}
        <button type="button" class="inline" dir="auto" onClick=${() => { onOpen?.(); store.openMemory(memory.id); }}>${clip(memory.title, 70)}</button></span></p>
    ${memory.status === 'active' && html`<div class="seg" role="group" aria-label="What to do with it">
      <button type="button" aria-pressed=${plan !== 'replace'} onClick=${() => setPlan('one')}>Keep both</button>
      <button type="button" aria-pressed=${plan === 'replace'} onClick=${() => setPlan('replace')}>Replace it</button>
    </div>`}
  </div>`;
}

function Parts({ parts, plan, setPlan, model }) {
  return html`<div class="parts">
    <div class="seg" role="group" aria-label="How to save it">
      <button type="button" aria-pressed=${plan === 'one' || plan === 'replace'} onClick=${() => setPlan('one')}>As one memory</button>
      <button type="button" aria-pressed=${plan === 'many'} onClick=${() => setPlan('many')}>As ${parts.length}</button>
      ${model && html`<button type="button" aria-pressed=${plan === 'distil'} onClick=${() => setPlan('distil')}>Only the facts</button>`}
    </div>
    ${plan === 'many' && html`<ol>${parts.map((part) => html`<li dir="auto">${part.topic && html`<small>${part.topic}</small>`}${clip(part.text.replace(/\s+/g, ' '), 130)}</li>`)}</ol>`}
    ${plan === 'distil' && html`<p>Your language model reads the text and saves the facts it finds.</p>`}
  </div>`;
}
