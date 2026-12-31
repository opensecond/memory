// Everything a person can change. Each action tells the service, refreshes the page, and says what
// happened in one short line.

import { api } from './api.js';
import { clip } from './lib/titles.js';
import { claim, closeMemory, get, inherit, load, openMemory, placeOf, toast } from './state.js';

/** The ways two memories can belong together, read from either end. */
export const KINDS = [
  { id: 'extends', out: 'Related to', back: 'Related to' },
  { id: 'part_of', out: 'Part of', back: 'Includes' },
  { id: 'requires', out: 'Needs', back: 'Needed by' },
  { id: 'solves', out: 'Solves', back: 'Solved by' },
  { id: 'contrasts_with', out: 'Contrasts with', back: 'Contrasts with' },
];
export const kindOf = (id) => KINDS.find((kind) => kind.id === id) ?? KINDS[0];

async function attempt(work) {
  try {
    return await work();
  } catch (err) {
    toast({ text: err.message, tone: 'bad' });
    return null;
  }
}

let serial = 0;

/**
 * A slot of its own for something written here. Without one, two notes that start with the same
 * words would share a slot, and the newer would replace the older. It has to stay a single word:
 * the engine takes names that share a word, such as `note_1` and `note_2`, for the same thing.
 */
const ownSlot = (name = 'note') => `${name}${Date.now()}${serial++}`;

const write = (fields) => api('facts', { attribute: ownSlot(), authority: 'owner', source: 'ui', ...fields });

/** Saves a thought as its own memory. */
export const remember = ({ space, text }) =>
  attempt(async () => {
    const receipt = await write({ space, value: text.trim() });
    claim(receipt.fact.id);
    await load();
    toast({ text: 'Remembered', quote: get().byId.get(receipt.fact.id)?.title, action: 'Open', run: () => openMemory(receipt.fact.id) });
    return receipt;
  });

/** Writes a memory for an idea that links already point to, and moves those links onto it. */
export const fulfil = ({ idea, text }) =>
  attempt(async () => {
    const receipt = await write({ space: idea.space, value: text.trim(), title: idea.title });
    const links = get().links.filter((link) => link.from === idea.id || link.to === idea.id);
    const swap = (id) => (id === idea.id ? receipt.fact.id : id);
    for (const link of links) {
      await api('graph/link', { ...only(link), from: swap(link.from), to: swap(link.to) });
      for (const [from, to] of link.stored) await api('graph/unlink', { space: link.space, from, to, kind: link.kind });
    }
    inherit(idea.id, receipt.fact.id);
    claim(receipt.fact.id);
    await load();
    toast({ text: 'Remembered', quote: idea.title, action: 'Open', run: () => openMemory(receipt.fact.id) });
    return receipt;
  });

const only = ({ space, kind, weight, rationale }) => ({ space, kind, weight, rationale });

/** Saves the parts of a longer text as separate memories. */
export const rememberAll = ({ space, parts }) =>
  attempt(async () => {
    for (const part of parts) {
      const own = part.topic ? { subject: part.topic, attribute: ownSlot('item') } : {};
      const receipt = await write({ space, value: part.text, ...own });
      claim(receipt.fact.id);
    }
    await load();
    toast({ text: `Remembered ${count(parts.length, 'thing')}` });
    return true;
  });

/** Lets the configured language model pull the facts out of a text and saves those. */
export const distil = ({ space, text }) =>
  attempt(async () => {
    const receipt = await api('ingest', { space, text });
    receipt.fact_ids.forEach(claim);
    await load();
    toast({ text: receipt.stored ? `Remembered ${count(receipt.stored, 'thing')}` : 'All of that was already known' });
    return receipt;
  });

/** Saves new wording as the next version of a memory. */
export const revise = (memory, text) =>
  attempt(async () => {
    const receipt = await api('facts/revise', { space: memory.space, fact_id: memory.id, value: text.trim() });
    inherit(memory.id, receipt.fact.id);
    claim(receipt.fact.id);
    await load();
    openMemory(receipt.fact.id);
    toast({ text: receipt.fact.id === memory.id ? 'Nothing changed' : 'Saved. The old wording is kept below it.' });
    return receipt;
  });

/** Forgets a memory. Undo saves the same text again, with its links and pin. */
export const forget = (memory) =>
  attempt(async () => {
    const links = get().links.filter((link) => link.from === memory.id || link.to === memory.id);
    const place = placeOf(memory.id);
    await api('forget', { space: memory.space, fact_id: memory.id });
    if (get().route.open === memory.id) closeMemory();
    await load();
    toast({ text: 'Forgotten', quote: memory.title, action: 'Undo', run: () => restore(memory, links, place) });
    return true;
  });

const restore = (memory, links, place) =>
  attempt(async () => {
    const receipt = await api('facts', {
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
    for (const link of links) {
      await api('graph/link', { ...only(link), from: swap(link.from), to: swap(link.to) });
    }
    inherit(memory.id, receipt.fact.id, place);
    claim(receipt.fact.id);
    await load();
    toast({ text: 'Back again', quote: memory.title, action: 'Open', run: () => openMemory(receipt.fact.id) });
  });

export const pin = (memory, pinned = !memory.pinned) =>
  attempt(async () => {
    await api('facts/pin', { space: memory.space, fact_id: memory.id, pinned });
    await load();
    toast({ text: pinned ? 'Pinned. Your apps see it first.' : 'Unpinned' });
  });

/** Tells the schedule that a memory still matters, so it stays easy to recall for longer. */
export const boost = (memory) =>
  attempt(async () => {
    const receipt = await api('review', { space: memory.space, item_id: memory.id, outcome: 'boost' });
    await load();
    toast({ text: `Strong again for about ${count(Math.max(1, Math.round(receipt.next_interval_days)), 'day')}` });
  });

export const link = ({ space, from, to, kind }) =>
  attempt(async () => {
    await api('graph/link', { space, from, to, kind });
    await load();
    toast({ text: 'Linked', action: 'Undo', run: () => unlink({ space, kind, stored: [[from, to]] }) });
  });

export const unlink = ({ space, kind, stored }) =>
  attempt(async () => {
    for (const [from, to] of stored) await api('graph/unlink', { space, from, to, kind });
    await load();
    toast({ text: 'Link removed' });
  });

export const resolve = (conflict, claimId) =>
  attempt(async () => {
    await api('conflicts/resolve', { space: conflict.space, conflict_id: conflict.conflict_id, claim_id: claimId });
    await load();
    toast({ text: 'Settled. The other version moved to history.' });
  });

export const addRule = ({ space, text, standing }) =>
  attempt(async () => {
    const rule = await api('lessons', { space, rule: text.trim(), standing });
    await load();
    toast({ text: standing ? 'New rule. Your apps follow it from now on.' : 'Rule on trial', quote: clip(rule.rule, 60) });
    return rule;
  });

export const keepRule = (rule) =>
  attempt(async () => {
    await api('lessons/promote', { space: rule.space, lesson_id: rule.lesson_id });
    await load();
    toast({ text: 'Your apps follow it from now on' });
  });

export const dropRule = (rule) =>
  attempt(async () => {
    await api('lessons/drop', { space: rule.space, lesson_id: rule.lesson_id });
    await load();
    toast({
      text: 'Rule dropped',
      action: 'Undo',
      run: () => addRule({ space: rule.space, text: rule.rule, standing: rule.status === 'standing' }),
    });
  });

/** Rereads everything in the given Spaces and writes their digests. */
export const summarise = (spaces) =>
  attempt(async () => {
    let written = 0;
    for (const space of spaces) written += (await api('consolidate', { space })).living_rollups;
    toast({ text: written ? `Wrote ${count(written, 'digest')}` : 'Not enough to write a digest yet' });
    return written;
  });

/** Switches one part of the engine and returns the new state of all parts. */
export const setMode = (id, mode) => attempt(async () => (await api('modules/mode', { module_id: id, mode })).manifest);

export async function copy(text, said = 'Copied') {
  try {
    await navigator.clipboard.writeText(text);
    toast({ text: said });
    return true;
  } catch {
    toast({ text: 'The browser did not allow copying', tone: 'bad' });
    return false;
  }
}

const MANY = { memory: 'memories' };

export const count = (n, word) => `${n.toLocaleString('en')} ${n === 1 ? word : (MANY[word] ?? `${word}s`)}`;
