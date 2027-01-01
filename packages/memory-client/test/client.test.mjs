import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ApiError,
  createHttpTransport,
  createMemoryClient,
  createMemoryStore,
  isMemoryEnabled,
  shownMemories,
} from '../src/index.js';

function makeMockTransport(spaceName, facts) {
  const calls = [];
  let memoryEnabled = true;
  return {
    calls,
    async request(path, opts = {}) {
      calls.push({ path, method: opts.method ?? (opts.body === undefined ? 'GET' : 'POST'), body: opts.body });
      if (path === 'switch') {
        if (opts.body !== undefined) memoryEnabled = Boolean(opts.body.enabled);
        return { enabled: memoryEnabled };
      }
      if (path === 'pulse') return { stamp: `s-${facts.length}-${memoryEnabled}`, used: [], memory_enabled: memoryEnabled };
      if (path.startsWith('overview')) {
        return {
          health: {
            status: 'ok',
            service: 'opensecond-memory',
            version: '0.1.0',
            readonly: false,
            memory_enabled: memoryEnabled,
            allowed_spaces: null,
            write_space: spaceName,
            multi_space_read: true,
            embeddings_enabled: true,
            reranker_enabled: true,
            extractor_enabled: false,
          },
          auth_required: false,
          spaces: [{ space: spaceName, active_facts: facts.length, concepts: facts.length, edges: 0, standing_lessons: 0, trial_lessons: 0, open_conflicts: 0, health_due: 0 }],
          attention: { conflicts: [], fading: [], trials: [] },
        };
      }
      if (path.startsWith('facts?')) return { facts };
      if (path.startsWith('map')) return { ideas: [], links: [], near: [], basis: {} };
      if (path.startsWith('lessons')) return { lessons: [] };
      if (path === 'models/health') {
        return {
          checked_at: 1_750_000_000,
          all_ready: true,
          ready_count: 3,
          required_count: 3,
          models_dir: '~/.opensecond-memory/models',
          install_all_command: 'install.sh --models all',
          update_command: 'install.sh --update --models all',
          models: [
            { id: 'embeddings', label: 'Embeddings', required: true, status: 'ready' },
            { id: 'reranker', label: 'Cross-Encoder Reranker', required: true, status: 'ready' },
            { id: 'memory_model', label: 'Cognitive Memory 4B', required: true, status: 'ready' },
          ],
        };
      }
      if (path === 'recall') {
        return { hits: [], elapsed_ms: 12, used_embeddings: true, reranked: true, abstained: false };
      }
      throw new ApiError(`unmocked ${path}`, 404);
    },
  };
}

test('createHttpTransport injects dynamic Bearer token and custom headers', async () => {
  let seenUrl = '';
  let seenHeaders = {};
  const transport = createHttpTransport({
    baseUrl: 'https://memory.example.com/',
    getToken: async () => 'tok-123',
    headers: { 'X-Tenant': 'acme' },
    fetch: async (url, init) => {
      seenUrl = url;
      seenHeaders = init.headers;
      return new Response(JSON.stringify({ status: 'ok' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    },
  });
  const client = createMemoryClient(transport);
  const res = await client.health();
  assert.equal(res.status, 'ok');
  assert.equal(seenUrl, 'https://memory.example.com/health');
  assert.equal(seenHeaders.Authorization, 'Bearer tok-123');
  assert.equal(seenHeaders['X-Tenant'], 'acme');
});

test('two MemoryStore instances remain 100% isolated with independent Spaces and routes', async () => {
  const factA = {
    id: 'alpha/general/one',
    space: 'alpha',
    subject: 'deploy',
    attribute: 'region',
    value: 'eu-central-1',
    title: 'Deploy region',
    category: 'general',
    authority: 'owner',
    source: 'ui',
    evidence: null,
    status: 'active',
    pinned: false,
    tags: [],
    entity_id: 'ent-1',
    slot_key: 'alpha/ent-1.region',
    claim_id: 'c-1',
    valid_from: 1_750_000_000,
    valid_until: null,
    created_at: 1_750_000_000,
    updated_at: 1_750_000_000,
    last_recalled_at: null,
    superseded_by: null,
    retrievability: 0.95,
  };
  const factB = { ...factA, id: 'beta/general/two', space: 'beta', value: 'us-east-1', title: 'Beta region' };

  const storeA = createMemoryStore(createMemoryClient(makeMockTransport('alpha', [factA])), {
    lockedSpace: 'alpha',
    routing: 'memory',
    pollIntervalMs: 0,
    persist: false,
  });
  const storeB = createMemoryStore(createMemoryClient(makeMockTransport('beta', [factB])), {
    lockedSpace: 'beta',
    routing: 'memory',
    pollIntervalMs: 0,
    persist: false,
  });

  await Promise.all([storeA.load(), storeB.load()]);

  assert.equal(storeA.get().phase, 'ready');
  assert.equal(storeB.get().phase, 'ready');
  assert.equal(storeA.get().modelsHealth?.all_ready, true);
  assert.equal(storeA.get().modelsHealth?.ready_count, 3);
  assert.equal(shownMemories(storeA.get())[0].id, 'alpha/general/one');
  assert.equal(shownMemories(storeB.get())[0].id, 'beta/general/two');

  // Opening a memory in storeA must never mutate storeB.
  storeA.openMemory('alpha/general/one');
  assert.equal(storeA.get().route.open, 'alpha/general/one');
  assert.equal(storeB.get().route.open, null);

  // Locked space prevents switching storeA away from alpha.
  storeA.set({ space: 'beta' });
  assert.equal(storeA.get().space, 'alpha');

  storeA.dispose();
  storeB.dispose();
});

test('setMemoryEnabled toggles the global switch and updates isMemoryEnabled', async () => {
  const transport = makeMockTransport('personal', []);
  const store = createMemoryStore(createMemoryClient(transport), {
    routing: 'memory',
    pollIntervalMs: 0,
    persist: false,
  });
  await store.load();
  assert.equal(isMemoryEnabled(store.get()), true);

  await store.actions.setMemoryEnabled(false);
  assert.equal(isMemoryEnabled(store.get()), false);
  assert.ok(transport.calls.some((c) => c.path === 'switch' && c.method === 'POST' && c.body?.enabled === false));
  assert.equal(store.get().toasts.length, 0, 'the band already says it');

  await store.actions.setMemoryEnabled(true);
  assert.equal(isMemoryEnabled(store.get()), true);
  assert.match(store.get().toasts[0].text, /on again.*tell your AI/);
  store.dispose();
});
