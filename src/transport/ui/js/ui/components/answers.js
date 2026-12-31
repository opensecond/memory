// Asking the memory: words match at once, then the engine answers by meaning and links as well.

import { html, useEffect, useMemo, useState } from '../../../vendor/preact-htm.js';
import { confidence, passage, search, signals, terms } from '../../client/lib/index.js';
import { useMemory, useMemoryStore } from '../context.js';
import { Bars, Icon, SpaceTag } from './bits.js';
import { Marked } from './prose.js';

const PAUSE = 260;

/**
 * Follows a question while it is typed.
 *
 * @returns `{ hits: [{ memory, sure, why }], busy, settled, ms, error }`. Until the engine has
 *   answered (`settled`), hits are plain word matches without `sure`.
 */
export function useRecall(text, space, { limit = 8 } = {}) {
  const store = useMemoryStore();
  const query = text.trim();
  const memories = useMemory((s) => s.memories);
  const [answer, setAnswer] = useState(null);
  const [error, setError] = useState(null);

  useEffect(() => {
    setError(null);
    if (query.length < 2) {
      setAnswer(null);
      return undefined;
    }
    const stop = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const res = await store.client.recall(
          { query, space: space ?? '*', limit, reinforce: false },
          { signal: stop.signal },
        );
        setAnswer({ query, space, hits: res.hits, ms: res.elapsed_ms, ways: { meaning: res.used_embeddings, reread: res.reranked } });
      } catch (err) {
        if (err.name !== 'AbortError') setError(err);
      }
    }, PAUSE);
    return () => {
      clearTimeout(timer);
      stop.abort();
    };
  }, [store, query, space, limit, memories.length]);

  return useMemo(() => {
    const settled = answer !== null && answer.query === query && answer.space === space;
    const byId = store.get().byId;
    const pool = space ? memories.filter((m) => m.space === space) : memories;
    const quick = query.length > 1 ? search(pool, query).slice(0, limit).map((memory) => ({ memory, sure: null, why: null })) : [];
    const deep = (answer?.hits ?? [])
      .map((hit) => ({ memory: byId.get(hit.fact.id), sure: confidence(hit), why: signals(hit) }))
      .filter((hit) => hit.memory);
    // While the engine thinks, show word matches, or keep the last answer if there are none.
    const hits = settled ? (deep.length ? deep : quick) : quick.length ? quick : query.length > 1 ? deep : [];
    return { hits, settled, busy: query.length > 1 && !settled && !error, ms: settled ? answer.ms : null, ways: answer?.ways, error };
  }, [query, space, answer, error, memories]);
}

const SURE = { strong: 'Strong match', good: 'Good match', loose: 'Loose match' };
const NEAREST = 3; // How many loose matches to show when there is nothing better.

/** Puts loose matches aside when there is something better. */
export function sift(hits) {
  const solid = hits.filter((hit) => hit.sure?.level !== 'loose');
  const count = solid.length || Math.min(NEAREST, hits.length);
  const order = solid.length ? [...solid, ...hits.filter((hit) => !solid.includes(hit))] : hits;
  return { first: order.slice(0, count), rest: order.slice(count), vague: hits.length > 0 && !solid.length };
}

/**
 * @param found  From `useRecall`.
 * @param hits   The part of it to show, best first.
 * @param rest   How many looser matches are held back.
 */
export function Answers({ found, hits, vague, rest, onMore, text, onPoint, onSelect, children }) {
  const { settled, busy, ms, ways, error } = found;
  const wanted = useMemo(() => terms(text), [text]);
  const how = ['words', ways?.meaning && 'meaning', 'links'].filter(Boolean);
  return html`<div class="answers" onMouseLeave=${() => onPoint?.(null)}>
    <p class="answers-head" role="status">
      ${error ? error.message
        : settled && !hits.length ? 'I have nothing on that.'
        : vague ? 'Nothing solid on that. The closest things I have:'
        : busy ? html`<span class="thinking">Looking by meaning too</span>`
        : settled ? html`Found by ${how.length > 2 ? `${how[0]}, ${how[1]} and ${how[2]}` : how.join(' and ')} in ${(ms / 1000).toFixed(ms < 95 ? 2 : 1)} s` : ''}
    </p>
    <ol>${hits.map((hit, i) => html`<${Answer} key=${hit.memory.id} hit=${hit} rank=${i + 1} best=${i === 0 && !vague} text=${text} wanted=${wanted} onPoint=${onPoint} onSelect=${onSelect} />`)}</ol>
    ${rest > 0 && html`<button type="button" class="aside-btn" onClick=${onMore}><${Icon} name="down" size=${16} /> ${rest === 1 ? 'One looser match' : `${rest} looser matches`}</button>`}
    ${children}
  </div>`;
}

function Answer({ hit, rank, best, text, wanted, onPoint, onSelect }) {
  const store = useMemoryStore();
  const { memory, sure, why } = hit;
  const { hue, open } = useMemory((s) => ({ hue: s.hues[memory.space], open: s.route.open === memory.id }));
  const part = useMemo(() => (memory.statement ? memory.text : passage(memory.body, text, best ? 340 : 170)), [memory, text, best]);
  const repeats = memory.statement || part === memory.title;
  const pick = () => {
    if (onSelect) onSelect(memory);
    else store.openMemory(memory.id);
  };
  return html`<li><button type="button" class="answer" data-best=${best} data-hue=${hue} data-open=${open}
      onClick=${pick} onMouseEnter=${() => onPoint?.(memory.id)} onFocus=${() => onPoint?.(memory.id)}>
    <span class="answer-top"><span class="rank">${rank}</span><${SpaceTag} space=${memory.space} />
      ${sure && html`<span class="sure" data-level=${sure.level}><${Bars} level=${sure.level} />${SURE[sure.level]}</span>`}</span>
    ${!repeats && html`<b dir="auto"><${Marked} text=${memory.title} wanted=${wanted} /></b>`}
    <span class=${repeats ? 'answer-say' : 'answer-part'} dir="auto"><${Marked} text=${part} wanted=${wanted} /></span>
    ${best && why && html`<span class="why" aria-label="Why this one">
      ${why.map((signal) => html`<span key=${signal.key}>${signal.label}<i style=${{ '--much': signal.value }}></i></span>`)}</span>`}
  </button></li>`;
}
