import React, { useMemo, useState } from 'react';
import { createMemoryClient } from '@opensecond/memory-client';
import {
  MemoryAsk,
  MemoryComposer,
  MemoryEnginePanel,
  MemoryList,
  MemoryMap,
  MemoryProvider,
  MemoryReader,
  MemoryStudio,
  useMemoryState,
} from '@opensecond/memory-ui/react';
import { createDemoTransport } from './mockTransport.js';

function HostSummaryStrip() {
  const { memories, spaces } = useMemoryState((s) => ({
    memories: s.memories,
    spaces: s.spaces,
  }));
  return (
    <div className="flex items-center gap-3 text-xs font-medium text-slate-500 dark:text-slate-400">
      <span className="inline-flex items-center gap-1.5 rounded-full bg-indigo-500/10 px-2.5 py-1 text-indigo-600 dark:text-indigo-300">
        {memories.length} memories
      </span>
      <span className="inline-flex items-center gap-1.5 rounded-full bg-slate-500/10 px-2.5 py-1">
        {spaces.length} spaces
      </span>
    </div>
  );
}

function ComposableDashboard() {
  const [selectedId, setSelectedId] = useState('proj:acme/architecture');
  const [showComposer, setShowComposer] = useState(false);

  return (
    <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
      <section className="space-y-6 lg:col-span-7">
        <div className="rounded-2xl border border-slate-200 bg-white p-5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h2 className="text-sm font-semibold tracking-tight text-slate-900 dark:text-slate-100">
                1. Embedded Ask Widget
              </h2>
              <p className="text-xs text-slate-500 dark:text-slate-400">
                Standalone <code>&lt;MemoryAsk /&gt;</code> sharing context with the Map &amp; Reader
              </p>
            </div>
            <button
              type="button"
              onClick={() => setShowComposer((v) => !v)}
              className="rounded-lg bg-indigo-600 px-3 py-1.5 text-xs font-medium text-white shadow-sm hover:bg-indigo-500"
            >
              {showComposer ? 'Close Note' : '+ Remember'}
            </button>
          </div>
          <MemoryAsk
            placeholder="Ask Acme memory (try: microkernel, tailwind, CSP)…"
            onSelectHit={(hit) => setSelectedId(hit.id)}
          />
          {showComposer && (
            <div className="mt-4 border-t border-slate-200 pt-4 dark:border-slate-800">
              <MemoryComposer
                inline={true}
                defaultSpace="proj:acme"
                onSaved={(fact) => {
                  if (fact?.id) setSelectedId(fact.id);
                  setShowComposer(false);
                }}
                onClose={() => setShowComposer(false)}
              />
            </div>
          )}
        </div>

        <div className="rounded-2xl border border-slate-200 bg-white p-5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h2 className="text-sm font-semibold tracking-tight text-slate-900 dark:text-slate-100">
                2. Embedded Living Map
              </h2>
              <p className="text-xs text-slate-500 dark:text-slate-400">
                <code>&lt;MemoryMap height={340} /&gt;</code> — click any node to inspect it in the Reader
              </p>
            </div>
            <HostSummaryStrip />
          </div>
          <MemoryMap
            height={340}
            selectedId={selectedId}
            onSelect={(mem) => setSelectedId(mem.id)}
          />
        </div>

        <div className="rounded-2xl border border-slate-200 bg-white p-5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
          <h2 className="mb-3 text-sm font-semibold tracking-tight text-slate-900 dark:text-slate-100">
            3. Pluggable Cognitive Engine Controls
          </h2>
          <MemoryEnginePanel />
        </div>
      </section>

      <aside className="space-y-6 lg:col-span-5">
        <div className="rounded-2xl border border-slate-200 bg-white p-5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
          <h2 className="mb-3 text-sm font-semibold tracking-tight text-slate-900 dark:text-slate-100">
            4. Inline Memory Reader
          </h2>
          <MemoryReader inline={true} memoryId={selectedId} />
        </div>

        <div className="rounded-2xl border border-slate-200 bg-white p-5 shadow-sm dark:border-slate-800 dark:bg-slate-900">
          <h2 className="mb-3 text-sm font-semibold tracking-tight text-slate-900 dark:text-slate-100">
            5. Filterable Memory List
          </h2>
          <MemoryList hideTabs={true} onSelect={(mem) => setSelectedId(mem.id)} />
        </div>
      </aside>
    </div>
  );
}

export default function App() {
  const [tab, setTab] = useState('widgets');
  const [theme, setTheme] = useState('light');
  const [mode, setMode] = useState('demo');
  const [liveUrl, setLiveUrl] = useState('http://127.0.0.1:8742');

  const client = useMemo(() => {
    if (mode === 'live') {
      return createMemoryClient({ baseUrl: liveUrl });
    }
    return createMemoryClient({ transport: createDemoTransport() });
  }, [mode, liveUrl]);

  const dark = theme === 'dark';

  return (
    <div className={dark ? 'dark min-h-screen bg-slate-950 text-slate-100' : 'min-h-screen bg-slate-50 text-slate-900'}>
      <header className="sticky top-0 z-30 border-b border-slate-200 bg-white/90 backdrop-blur dark:border-slate-800 dark:bg-slate-900/90">
        <div className="mx-auto flex max-w-7xl flex-wrap items-center justify-between gap-4 px-6 py-3.5">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-indigo-600 text-xs font-bold text-white shadow-sm">
              AW
            </div>
            <div>
              <h1 className="text-sm font-semibold tracking-tight">Acme Workspace</h1>
              <p className="text-[11px] text-slate-500 dark:text-slate-400">
                React 19 + Tailwind CSS v4 hosting <code>@opensecond/memory-ui</code>
              </p>
            </div>
          </div>

          <nav className="flex items-center gap-1 rounded-xl bg-slate-100 p-1 dark:bg-slate-800">
            <button
              type="button"
              onClick={() => setTab('widgets')}
              className={`rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                tab === 'widgets'
                  ? 'bg-white text-slate-900 shadow-sm dark:bg-slate-700 dark:text-white'
                  : 'text-slate-600 hover:text-slate-900 dark:text-slate-300'
              }`}
            >
              Composable Widgets
            </button>
            <button
              type="button"
              onClick={() => setTab('studio')}
              className={`rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                tab === 'studio'
                  ? 'bg-white text-slate-900 shadow-sm dark:bg-slate-700 dark:text-white'
                  : 'text-slate-600 hover:text-slate-900 dark:text-slate-300'
              }`}
            >
              Full Drop-In Studio
            </button>
          </nav>

          <div className="flex items-center gap-2">
            <select
              aria-label="Transport source"
              value={mode}
              onChange={(e) => setMode(e.target.value)}
              className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
            >
              <option value="demo">Custom Transport (In-Memory Demo)</option>
              <option value="live">Live HTTP Server</option>
            </select>
            {mode === 'live' && (
              <input
                type="url"
                value={liveUrl}
                onChange={(e) => setLiveUrl(e.target.value)}
                className="w-44 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs dark:border-slate-700 dark:bg-slate-800"
              />
            )}
            <button
              type="button"
              onClick={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
              className="rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs font-medium hover:bg-slate-100 dark:border-slate-700 dark:bg-slate-800 dark:hover:bg-slate-700"
            >
              {dark ? 'Light Mode' : 'Dark Mode'}
            </button>
          </div>
        </div>
      </header>

      <main className="mx-auto max-w-7xl px-6 py-6">
        <MemoryProvider
          client={client}
          theme={theme}
          pollIntervalMs={0}
          className="acme-branded rounded-2xl p-1"
        >
          {tab === 'widgets' ? (
            <ComposableDashboard />
          ) : (
            <div className="overflow-hidden rounded-2xl border border-slate-200 shadow-sm dark:border-slate-800">
              <MemoryStudio
                theme={theme}
                routing="memory"
                enableShortcuts={false}
              />
            </div>
          )}
        </MemoryProvider>
      </main>
    </div>
  );
}
