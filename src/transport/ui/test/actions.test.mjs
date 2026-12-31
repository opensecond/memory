import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';

// What the page needs from a browser to save something.
const stored = new Map();
const storage = { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, String(value)), removeItem: (key) => stored.delete(key) };
Object.assign(globalThis, {
  localStorage: storage,
  sessionStorage: storage,
  innerWidth: 1280,
  innerHeight: 800,
  location: { hash: '' },
  history: { state: null, pushState() {}, replaceState() {}, back() {} },
  setTimeout: () => 0, // Messages stay until the next test instead of keeping the process alive.
  Path2D: class {
    moveTo() {}
    closePath() {}
    quadraticCurveTo() {}
  },
});

const { boost, fulfil, link, remember, rememberAll } = await import('../js/actions.js');
const { get, homeSpace, questions, set } = await import('../js/state.js');

/** A service that answers like the real one and writes down what it was asked to change. */
const service = { facts: [], links: [], ideas: [], posts: [], fail: null };
const fact = (id, fields = {}) => ({
  id, space: 'home', subject: id, attribute: 'note1', value: id, title: id, category: 'other', status: 'active', authority: 'owner',
  source: 'ui', tags: [], evidence: null, pinned: false, retrievability: 1, created_at: 1, updated_at: 1, ...fields,
});
globalThis.fetch = async (url, { method, body }) => {
  const path = url.replace('/api/', '').split('?')[0];
  const answer = (value, status = 200) => ({ ok: status < 400, status, json: async () => value });
  if (method === 'GET') {
    return answer({
      pulse: { stamp: `${service.facts.length}`, used: [] },
      overview: { health: { readonly: false, write_space: 'home' }, auth_required: false, spaces: [{ space: 'home' }], attention: { conflicts: [] } },
      facts: { facts: service.facts },
      map: { ideas: service.ideas, links: service.links, near: [], basis: {} },
      lessons: { lessons: [] },
    }[path]);
  }
  const fields = JSON.parse(body);
  service.posts.push({ path, ...fields });
  if (service.fail) return answer(service.fail, 403);
  if (path === 'facts') {
    const added = fact(`home/${fields.attribute}`, { value: fields.value, title: fields.title ?? fields.value, attribute: fields.attribute });
    service.facts.push(added);
    return answer({ fact: added }, 201);
  }
  return answer({ next_interval_days: 21 });
};

beforeEach(() => {
  Object.assign(service, { facts: [], links: [], ideas: [], posts: [], fail: null });
  set({ toasts: [] });
});

const slots = () => service.posts.filter((p) => p.path === 'facts').map((p) => p.attribute);

// The engine takes attribute names that share a word for the same thing and lets the newer text
// replace the older, so a slot must be one word and never repeat.
test('everything written here gets a slot of its own, named by a single word', async () => {
  await remember({ space: 'home', text: ' The key hangs behind the door ' });
  await remember({ space: 'home', text: 'The key hangs behind the clock' });
  await rememberAll({ space: 'home', parts: [{ text: 'Check fuel', topic: 'Boat' }, { text: 'Check ropes', topic: 'Boat' }, { text: 'Call Sam', topic: null }] });
  assert.equal(service.posts[0].value, 'The key hangs behind the door');
  assert.equal(new Set(slots()).size, 5);
  for (const slot of slots()) assert.match(slot, /^[a-z]+\d+$/);
  assert.equal(get().memories.length, 5);
});

test('writing about an idea moves its links onto the new memory', async () => {
  const saved = { space: 'home', from: 'home/a', to: 'waiting-list', kind: 'part_of', weight: 1, rationale: '', stored: [['home/a', 'waiting-list']] };
  service.facts = [fact('home/a')];
  service.links = [saved];
  service.ideas = [{ id: 'waiting-list', space: 'home', title: 'waiting-list' }];
  set({ links: [saved] });
  await fulfil({ idea: { id: 'waiting-list', space: 'home', title: 'Waiting list' }, text: 'Twelve people wait' });
  const [written, linked, cut] = service.posts;
  assert.equal(written.title, 'Waiting list');
  assert.deepEqual([linked.path, linked.from, linked.to], ['graph/link', 'home/a', `home/${written.attribute}`]);
  assert.deepEqual([cut.path, cut.from, cut.to], ['graph/unlink', 'home/a', 'waiting-list']);
});

test('a refusal is said in words and changes nothing', async () => {
  service.fail = { error: 'memory is read-only' };
  assert.equal(await link({ space: 'home', from: 'a', to: 'b', kind: 'extends' }), null);
  assert.equal(get().toasts.at(-1).text, 'This memory is open for reading only.');
  assert.equal(get().toasts.at(-1).tone, 'bad');
});

test('fading memories are asked about, the weakest first, until they are strong again', async () => {
  service.facts = [fact('home/a', { retrievability: 0.55 }), fact('home/b', { retrievability: 0.31 }), fact('home/c', { retrievability: 0.8 }), fact('home/d', { retrievability: null })];
  await boost({ space: 'home', id: 'home/c' });
  assert.equal(get().toasts.at(-1).text, 'Strong again for about 21 days');
  assert.deepEqual(questions(get()).map((q) => q.memory.id), ['home/b', 'home/a']);
  set({ later: new Set(['f|home/b']) });
  assert.deepEqual(questions(get()).map((q) => q.memory.id), ['home/a']);
  assert.equal(homeSpace(get()), 'home');
});
