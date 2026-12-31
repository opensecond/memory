// Custom in-memory `MemoryTransport` demonstrating how host apps (Electron IPC, Tauri invoke,
// BFF API proxies, or Storybook/tests) plug directly into `@opensecond/memory-client` without
// requiring direct browser-to-daemon HTTP calls.

const NOW = Math.floor(Date.now() / 1000);
const DAY = 86_400;

export function createDemoTransport() {
  let stamp = 1;
  const facts = [
    {
      id: 'proj:acme/architecture',
      space: 'proj:acme',
      subject: 'acme',
      attribute: 'architecture',
      title: 'Microkernel workspace boundaries',
      value: 'Keep the memory kernel zero-I/O and isolate lexical, vector, graph, rerank, and store crates behind trait boundaries so any plugin can be deleted cleanly.',
      category: 'decision',
      status: 'active',
      authority: 'owner',
      source: 'demo',
      tags: ['architecture', 'rust'],
      evidence: null,
      pinned: true,
      retrievability: 0.96,
      created_at: NOW - 8 * DAY,
      updated_at: NOW - 2 * DAY,
    },
    {
      id: 'proj:acme/ui_sdk',
      space: 'proj:acme',
      subject: 'acme',
      attribute: 'ui_sdk',
      title: 'Embeddable UI CSS scoping contract',
      value: 'Wrap every component rule inside `@layer opensecond-memory` and `.osm-root` with `--osm-*` custom properties so React + Tailwind host apps never see CSS collisions.',
      category: 'decision',
      status: 'active',
      authority: 'owner',
      source: 'demo',
      tags: ['ui', 'css'],
      evidence: null,
      pinned: false,
      retrievability: 0.89,
      created_at: NOW - 5 * DAY,
      updated_at: NOW - DAY,
    },
    {
      id: 'proj:acme/release_check',
      space: 'proj:acme',
      subject: 'acme',
      attribute: 'release_check',
      title: 'Zero-CDN standalone binary requirement',
      value: 'The standalone binary serves embedded fonts, scripts, and scoped CSS with strict CSP `default-src \'none\'` and zero runtime Node.js requirement.',
      category: 'preference',
      status: 'active',
      authority: 'owner',
      source: 'demo',
      tags: ['security', 'csp'],
      evidence: null,
      pinned: false,
      retrievability: 0.42,
      created_at: NOW - 14 * DAY,
      updated_at: NOW - 10 * DAY,
    },
    {
      id: 'engineering/testing',
      space: 'engineering',
      subject: 'testing',
      attribute: 'workspace_guards',
      title: 'Verify plugin deletion compiles cleanly',
      value: 'Always assert that removing any optional plugin feature compiles the core kernel without errors and preserves full recall parity on remaining stages.',
      category: 'lesson',
      status: 'active',
      authority: 'owner',
      source: 'demo',
      tags: ['testing'],
      evidence: null,
      pinned: false,
      retrievability: 0.91,
      created_at: NOW - 4 * DAY,
      updated_at: NOW - DAY,
    },
    {
      id: 'personal/workflow',
      space: 'personal',
      subject: 'workflow',
      attribute: 'editor',
      title: 'Prefer composable headless SDK primitives',
      value: 'Expose a zero-dependency headless client alongside drop-in studio and individual widgets so teams can embed either a full page or a single Ask bar.',
      category: 'preference',
      status: 'active',
      authority: 'owner',
      source: 'demo',
      tags: ['sdk'],
      evidence: null,
      pinned: false,
      retrievability: 0.84,
      created_at: NOW - 3 * DAY,
      updated_at: NOW - DAY,
    },
  ];

  const links = [
    {
      space: 'proj:acme',
      from: 'proj:acme/architecture',
      to: 'proj:acme/ui_sdk',
      kind: 'extends',
      weight: 0.92,
      rationale: 'Both share the same plug-and-play module boundary design.',
      stored: [['proj:acme/architecture', 'proj:acme/ui_sdk']],
    },
    {
      space: 'proj:acme',
      from: 'proj:acme/ui_sdk',
      to: 'proj:acme/release_check',
      kind: 'requires',
      weight: 0.85,
      rationale: 'Standalone binary embeds the exact same scoped UI package.',
      stored: [['proj:acme/ui_sdk', 'proj:acme/release_check']],
    },
    {
      space: 'engineering',
      from: 'engineering/testing',
      to: 'proj:acme/architecture',
      kind: 'solves',
      weight: 0.8,
      rationale: 'Boundary tests enforce microkernel isolation.',
      stored: [['engineering/testing', 'proj:acme/architecture']],
    },
  ];

  const manifest = {
    ingest_stages: [
      { id: 'fact_upsert', mode: 'active', description: 'Stores structured facts with slot normalization and belief revision' },
    ],
    primary_retrievers: [
      { id: 'fts5', mode: 'active', description: 'BM25 full-text lexical retriever (SQLite FTS5)' },
      { id: 'vector', mode: 'active', description: 'Dense semantic cosine embedding retriever' },
    ],
    expansion_retrievers: [
      { id: 'concept_graph', mode: 'active', description: 'Space-isolated 2-hop concept graph expansion' },
      { id: 'iterative_bridge', mode: 'active', description: 'Bounded 2-step bridge-entity recall verifier' },
    ],
    fusion: { id: 'adaptive_hybrid', mode: 'active', description: 'Confidence-adaptive RRF + FSRS-5 freshness fusion' },
    reranker: { id: 'bge_reranker', mode: 'active', description: 'Stage-2 cross-encoder neural reranker' },
    abstention_gate: { id: 'threshold_gate', mode: 'active', description: 'Post-rerank calibrated abstention gate' },
  };

  function allManifestModules() {
    return [
      ...manifest.ingest_stages,
      ...manifest.primary_retrievers,
      ...manifest.expansion_retrievers,
      manifest.fusion,
      manifest.reranker,
      manifest.abstention_gate,
    ].filter(Boolean);
  }

  const lessons = [
    {
      id: 'lesson:1',
      space: 'engineering',
      rule: 'Run workspace boundary and plugin deletion checks before merging new crates.',
      status: 'standing',
      confidence: 0.95,
      created_at: NOW - 6 * DAY,
      updated_at: NOW - 2 * DAY,
    },
  ];

  function spacesList() {
    const counts = new Map();
    for (const f of facts) {
      counts.set(f.space, (counts.get(f.space) ?? 0) + 1);
    }
    return [...counts.entries()].map(([space, count]) => ({ space, active_facts: count, lessons: space === 'engineering' ? lessons.length : 0 }));
  }

  return {
    async request(path, { method, body } = {}) {
      const m = method ?? (body === undefined ? 'GET' : 'POST');
      const clean = String(path).replace(/^\/?(?:api\/)?/, '').split('?')[0];
      if (m === 'GET') {
        if (clean === 'health') return { ok: true, version: '0.1.0-demo', readonly: false };
        if (clean === 'pulse') return { stamp: String(stamp), used: [] };
        if (clean === 'overview') {
          return {
            health: {
              version: '0.1.0-demo',
              readonly: false,
              write_space: 'proj:acme',
              embeddings_enabled: true,
              reranker_enabled: true,
              extractor_enabled: true,
            },
            auth_required: false,
            spaces: spacesList(),
            attention: { conflicts: [] },
          };
        }
        if (clean === 'facts') return { facts: facts.map((f) => ({ valid_from: f.created_at, ...f })) };
        if (clean === 'facts/trail') return { trail: [] };
        if (clean === 'map' || clean === 'graph') return { ideas: [], links: [...links], near: [], basis: {} };
        if (clean === 'lessons') return { lessons: [...lessons] };
        if (clean === 'modules') return { manifest };
        if (clean === 'history') {
          return {
            entries: facts.map((f, i) => ({
              id: `rev-${i + 1}`,
              space: f.space,
              fact_id: f.id,
              kind: 'expanded',
              summary: f.title,
              at_secs: f.updated_at,
            })),
          };
        }
        if (clean === 'setup') {
          return { mcp_url: 'http://127.0.0.1:8742/mcp', auth_required: false };
        }
        if (clean === 'rollups') return { rollups: [] };
      }

      if (m === 'POST') {
        if (clean === 'recall') {
          const q = (body?.query ?? '').toLowerCase();
          const sp = body?.space && body.space !== '*' ? body.space : null;
          const terms = q.split(/\s+/).filter((t) => t.length > 1);
          const hits = facts
            .filter((f) => !sp || f.space === sp)
            .map((f) => {
              const hay = `${f.title} ${f.value} ${f.tags.join(' ')} ${f.space}`.toLowerCase();
              const matched = terms.filter((t) => hay.includes(t)).length;
              const score = terms.length ? matched / terms.length : 0;
              return { fact: f, score, why: matched ? ['demo_lexical'] : [] };
            })
            .filter((h) => h.score > 0)
            .sort((a, b) => b.score - a.score)
            .slice(0, body?.limit ?? 8);
          return { hits, elapsed_ms: 4 };
        }
        if (clean === 'facts') {
          const id = `${body.space}/${body.attribute ?? `note_${Date.now()}`}`;
          const created = {
            id,
            space: body.space ?? 'proj:acme',
            subject: body.subject ?? 'note',
            attribute: body.attribute ?? `note_${Date.now()}`,
            title: body.title ?? body.value.slice(0, 48),
            value: body.value,
            category: body.category ?? 'other',
            status: 'active',
            authority: 'owner',
            source: 'react-host',
            tags: body.tags ?? [],
            evidence: null,
            pinned: false,
            retrievability: 1,
            created_at: Math.floor(Date.now() / 1000),
            updated_at: Math.floor(Date.now() / 1000),
          };
          facts.unshift(created);
          stamp += 1;
          return { fact: created };
        }
        if (clean === 'modules/mode') {
          const mod = allManifestModules().find((x) => x.id === body.id);
          if (mod) mod.mode = body.mode;
          stamp += 1;
          return { ok: true, manifest };
        }
        if (clean === 'review') {
          const f = facts.find((x) => x.id === body.id);
          if (f) f.retrievability = 0.99;
          stamp += 1;
          return { next_interval_days: 28 };
        }
        if (clean === 'forget') {
          const idx = facts.findIndex((f) => f.id === body.fact_id);
          if (idx >= 0) facts.splice(idx, 1);
          stamp += 1;
          return { forgotten: true };
        }
      }

      return {};
    },
  };
}
