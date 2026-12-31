# `@opensecond/memory-client`

Zero-dependency headless ESM/TypeScript client, pluggable `MemoryTransport`, instance-scoped reactive `MemoryStore`, and Living Map layout engine for `opensecond-memory`.

## Quickstart

```ts
import { createMemoryClient, createMemoryStore } from '@opensecond/memory-client';

const client = createMemoryClient({
  baseUrl: 'http://127.0.0.1:8742',
  getToken: () => myAuth.getToken(),
});

const { hits } = await client.recall({ query: 'architecture decisions', space: '*' });

// Or mount a reactive, instance-isolated store:
const store = createMemoryStore(client, { initialSpace: 'proj:acme' });
await store.load();
console.log(store.get().memories);
store.dispose();
```

## Subpath Exports

- `@opensecond/memory-client` — `createHttpTransport`, `createMemoryClient`, `createMemoryStore`, `ApiError`, selectors (`questions`, `shownMemories`, `shownLessons`, `canWrite`, `homeSpace`)
- `@opensecond/memory-client/transport` — transport & API client primitives only
- `@opensecond/memory-client/store` — instance-scoped store factory only
- `@opensecond/memory-client/map` — deterministic Living Map layout, contours, labels, and canvas renderer
- `@opensecond/memory-client/lib` — pure text, Markdown, EN/AR search, diffing, digest, and time helpers
