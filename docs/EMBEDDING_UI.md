# Embedding OpenSecond Memory UI (`@opensecond/memory-client` & `@opensecond/memory-ui`)

OpenSecond Memory ships both a zero-dependency standalone binary UI (`opensecond-memory ui`) **and** importable npm packages built from the exact same source of truth:

- **`@opensecond/memory-client`** — zero-dependency headless ESM/TypeScript client, pluggable `MemoryTransport`, instance-scoped reactive `MemoryStore`, and deterministic Living Map layout engine.
- **`@opensecond/memory-ui`** — CSS-isolated, multi-framework UI component library supporting **React 18/19**, **Preact / Vanilla ESM**, and **Web Components** (`<opensecond-memory-*>`).

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="readme/widgets-phone.webp">
    <img src="readme/widgets.webp" width="1000" alt="Three widgets in three made-up apps. A notebook with the memory map, a blue help desk that answers what does it cost, and a green console that asks which of two claims about a boat show is true.">
  </picture>
</p>

---

## 1. Install

> **Note:** `@opensecond/memory-client` and `@opensecond/memory-ui` are currently workspace packages inside this repository (`packages/memory-client` and `packages/memory-ui`) while npm publishing is being finalized.

Inside a checkout of this repo:

```bash
pnpm install
```

To install them into another project (resolving internal `workspace:*` references cleanly):

```bash
# Inside your opensecond/memory checkout:
pnpm -r --filter './packages/*' pack --pack-destination ~/osm-packages

# Inside your host app:
npm install ~/osm-packages/*.tgz
```

> **React / Next.js / Vite apps:** import from `@opensecond/memory-ui/react`.  
> **Preact / Vanilla ESM apps:** import from `@opensecond/memory-ui`.  
> **Vue / Svelte / Astro / Angular / HTML:** import from `@opensecond/memory-ui/elements`.

---

## 2. Quickstart — Drop-In Full Memory Studio (React)

```tsx
import '@opensecond/memory-ui/fonts.css';   // optional Geist font bundle
import '@opensecond/memory-ui/styles.css';  // strictly scoped to `.osm-root` inside `@layer opensecond-memory`

import { MemoryStudio } from '@opensecond/memory-ui/react';

export function MemoryPage() {
  return (
    <MemoryStudio
      baseUrl="https://memory.example.com"
      getToken={() => auth.getAccessToken()}
      routing="memory"       // never hijacks your host router
      theme="auto"           // "light" | "dark" | "auto"
      hideHeader={false}
    />
  );
}
```

---

## 3. Composable Widgets Inside Any Host Dashboard

Share a single live `MemoryStore` across multiple widgets with `<MemoryProvider>`:

```tsx
import { useState } from 'react';
import {
  MemoryAsk,
  MemoryComposer,
  MemoryEnginePanel,
  MemoryList,
  MemoryMap,
  MemoryProvider,
  MemoryReader,
  useMemoryState,
} from '@opensecond/memory-ui/react';

export function WorkspaceMemoryTab({ token }: { token: string }) {
  const [selectedId, setSelectedId] = useState<string | null>(null);

  return (
    <MemoryProvider baseUrl="https://memory.example.com" token={token} theme="auto">
      <div className="grid grid-cols-12 gap-6">
        <div className="col-span-7 space-y-6">
          <MemoryAsk
            placeholder="Ask your workspace memory…"
            onSelectHit={(hit) => setSelectedId(hit.id)}
          />
          <MemoryMap
            height={380}
            selectedId={selectedId ?? undefined}
            onSelect={(memory) => setSelectedId(memory.id)}
          />
          <MemoryEnginePanel />
        </div>
        <div className="col-span-5 space-y-6">
          <MemoryReader inline memoryId={selectedId ?? undefined} />
          <MemoryList hideTabs onSelect={(memory) => setSelectedId(memory.id)} />
        </div>
      </div>
    </MemoryProvider>
  );
}
```

### Available Composable Widgets

| Component | Purpose |
| --- | --- |
| `<MemoryStudio />` | Full drop-in Memory Studio experience |
| `<MemoryMap />` | Interactive Living Map with Space contours & concept links |
| `<MemoryAsk />` | Instant lexical + semantic/graph/rerank ask bar & answers |
| `<MemoryList />` | Filterable, Space-aware memory cards grid |
| `<MemoryCard />` | Single memory card |
| `<MemoryReader />` | Inline or slide-out memory reader with revision trail & FSRS review |
| `<MemoryComposer />` | Inline or modal note/rule composer with smart list splitting |
| `<MemoryAttention />` | Conflicts, trial rules, and fading FSRS-5 memory queue |
| `<MemoryDigests />` | Consolidated L1/L2 memory digests |
| `<MemoryRules />` | Standing and trial lessons |
| `<MemoryEnginePanel />` | Plug-and-play pipeline stage controls (`On` / `Watch` / `Off`) |
| `<MemoryModelsPanel />` | Live local model health checklist (`Embeddings`, `Reranker`, `Cognitive Memory 4B`) |
| `<MemoryConnectPanel />` | MCP setup snippets for coding agents |
| `<MemoryHistoryPanel />` | Belief-revision audit timeline |
| `<MemorySpaceSwitcher />` | Space scope selector |
| `<MemoryCommandPalette />` | `⌘K` / `Ctrl+K` command palette |

---

## 4. Custom `MemoryTransport` (Electron IPC, Tauri, BFF Proxy, Tests)

Host apps do not need direct browser-to-daemon HTTP calls. Implement the single-method `MemoryTransport` interface:

```ts
import { createMemoryClient } from '@opensecond/memory-client';

const ipcTransport = {
  async request(path: string, opts?: { method?: string; body?: unknown; signal?: AbortSignal }) {
    return window.electronAPI.invoke('memory:request', { path, ...opts });
  },
};

const client = createMemoryClient({ transport: ipcTransport });
// Pass directly to <MemoryProvider client={client}> or <MemoryStudio client={client} />
```

---

## 5. Framework-Agnostic Web Components (Vue, Svelte, Astro, HTML)

```html
<link rel="stylesheet" href="node_modules/@opensecond/memory-ui/src/styles/styles.css" />
<script type="module">
  import '@opensecond/memory-ui/elements';
</script>

<opensecond-memory-map
  base-url="https://memory.example.com"
  space="proj:acme"
  height="420px"
  theme="dark"
></opensecond-memory-map>
```

Events bubble with `composed: true`: `osm-select`, `osm-space-change`, `osm-navigate`, `osm-error`.

---

## 6. CSS Isolation & Host Brand Theming

Every rule in `@opensecond/memory-ui/styles.css` is wrapped inside:

```css
@layer opensecond-memory {
  .osm-root { ... }
}
```

- **Zero global CSS leakage:** No `:root`, `html`, or `body` rules — safe to import alongside Tailwind CSS v3/v4, MUI, Chakra, Radix, or custom resets.
- **Brand theming via `--osm-*` tokens:** Override custom properties on any `.osm-root` container (or your own wrapper class passed via `className`):

```css
.my-brand-memory {
  --osm-accent: #4f46e5;
  --osm-cta: #4f46e5;
  --osm-cta-dark: #818cf8;
  --osm-on-cta-dark: #0f172a;
  --osm-paper: #ffffff;
  --osm-paper-dark: #0b1120;
  --osm-radius: 16px;
  --osm-sans: "Inter", system-ui, sans-serif;
}
```

---

## 7. Server CORS & Origin Hardening for Cross-Origin Embedding

When hosting `@opensecond/memory-ui` on a different origin than `opensecond-memory`:

```bash
opensecond-memory serve \
  --listen 127.0.0.1:8742 \
  --allow-origin https://app.example.com \
  --allow-host memory.example.com \
  --token "$MEMORY_TOKEN"
```

- Explicit origins enable `CORS` preflight (`OPTIONS`) and `Access-Control-Allow-Origin` headers.
- `--allow-host` permits requests arriving via reverse proxies or mesh hostnames while still blocking DNS-rebinding attacks.
- Browser mutations require `Content-Type: application/json`.

---

## 8. Working Example

See [`examples/react-host/`](../examples/react-host/) for a complete Vite + React 19 + Tailwind CSS v4 host application demonstrating both drop-in `<MemoryStudio />` and composable widgets with a custom `MemoryTransport`, light/dark switching, and `--osm-*` brand theming.
