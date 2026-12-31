// First-class React 18 & React 19 adapter for @opensecond/memory-ui.
// Uses an isolated Preact-island mount bridge sharing a single MemoryStore through React Context,
// so React / Next.js / Vite / Electron host apps get native React props & hooks with ZERO
// React/Preact reconciler conflicts and ZERO bundler alias hacks.

import React, {
  createContext,
  createElement,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { createMemoryClient, createMemoryStore, shallowEqual } from '@opensecond/memory-client';
import { MemoryContext } from './context.js';
import * as W from './widgets.js';
import * as EW from './enterprise_widgets.js';
import { h as preactH, render as preactRender } from './vendor/preact-htm.js';

const ReactMemoryContext = createContext(null);

function resolveSystemTheme() {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return 'light';
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

/**
 * React Provider creating an isolated `MemoryStore` + scoped `.osm-root` styling boundary.
 * All nested `@opensecond/memory-ui/react` widgets (`MemoryMap`, `MemoryAsk`, `MemoryReader`,
 * etc.) share this single live store automatically.
 */
export function MemoryProvider({
  store: externalStore = null,
  client: externalClient = null,
  baseUrl = '',
  token = '',
  getToken = null,
  headers = null,
  space = undefined,
  initialSpace = null,
  lockedSpace = null,
  initialPage = 'start',
  routing = 'memory',
  pollIntervalMs = 6_000,
  persist = false,
  storagePrefix = 'osm',
  readonly = false,
  theme = 'auto',
  className = '',
  style = undefined,
  onSelectMemory = null,
  onSpaceChange = null,
  onNavigate = null,
  onUnauthorized = null,
  onToast = null,
  children,
}) {
  const [sysTheme, setSysTheme] = useState(resolveSystemTheme);
  const [localTheme, setLocalTheme] = useState(null);

  useEffect(() => {
    setLocalTheme(null);
  }, [theme]);

  useEffect(() => {
    if (theme !== 'auto' || typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return undefined;
    }
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = () => setSysTheme(mq.matches ? 'dark' : 'light');
    mq.addEventListener?.('change', onChange);
    return () => mq.removeEventListener?.('change', onChange);
  }, [theme]);

  const resolvedTheme = localTheme ?? (theme === 'auto' ? sysTheme : theme);

  const ownedStore = useMemo(() => {
    if (externalStore) return null;
    const client =
      externalClient ??
      createMemoryClient({
        baseUrl,
        token,
        ...(getToken ? { getToken } : {}),
        ...(headers ? { headers } : {}),
      });
    return createMemoryStore(client, {
      initialSpace: space ?? initialSpace,
      lockedSpace,
      initialPage,
      routing,
      pollIntervalMs,
      persist,
      storagePrefix,
      readonly,
      onSelectMemory,
      onSpaceChange,
      onNavigate,
      onUnauthorized,
      onToast,
    });
  }, [externalStore, externalClient, baseUrl, token, lockedSpace, routing, pollIntervalMs, persist, storagePrefix, readonly]);

  const store = externalStore ?? ownedStore;

  useEffect(() => {
    store.toggleTheme = () => {
      setLocalTheme((prev) => ((prev ?? resolvedTheme) === 'dark' ? 'light' : 'dark'));
      store.bumpTheme();
    };
    store.getTheme = () => resolvedTheme;
    store.bumpTheme();
  }, [store, resolvedTheme]);

  useEffect(() => {
    if (space !== undefined && store.get().space !== space) {
      store.set({ space });
    }
  }, [store, space]);

  useEffect(() => {
    if (!ownedStore) return undefined;
    ownedStore.start();
    ownedStore.load();
    return () => ownedStore.dispose();
  }, [ownedStore]);

  return createElement(
    ReactMemoryContext.Provider,
    { value: { store, theme: resolvedTheme, rootClassName: className, rootStyle: style } },
    children,
  );
}

/** Returns the active `MemoryStore` inside `<MemoryProvider>`. */
export function useMemoryStore() {
  const ctx = useContext(ReactMemoryContext);
  if (!ctx) throw new Error('useMemoryStore() must be called inside <MemoryProvider>.');
  return ctx.store;
}

/** Returns the active `MemoryClient` inside `<MemoryProvider>`. */
export function useMemoryClient() {
  return useMemoryStore().client;
}

/** Subscribes a React component to a selected slice of `MemoryStore`. */
export function useMemoryState(selector = (s) => s) {
  const store = useMemoryStore();
  const cacheRef = useRef({ initialized: false, value: undefined });
  const getSnapshot = () => {
    const next = selector(store.get());
    if (!cacheRef.current.initialized || !shallowEqual(cacheRef.current.value, next)) {
      cacheRef.current = { initialized: true, value: next };
    }
    return cacheRef.current.value;
  };
  return useSyncExternalStore(store.subscribe, getSnapshot, getSnapshot);
}

/** React hook returning the live Space list from `<MemoryProvider>`. */
export function useMemorySpaces() {
  return useMemoryState((s) => s.spaces);
}

/** React hook executing debounced live recall against `<MemoryProvider>`'s client. */
export function useMemoryRecall(query, { space = '*', limit = 8, debounceMs = 240 } = {}) {
  const client = useMemoryClient();
  const [state, setState] = useState({ hits: [], loading: false, elapsedMs: null, error: null });

  useEffect(() => {
    const q = (query ?? '').trim();
    if (q.length < 2) {
      setState({ hits: [], loading: false, elapsedMs: null, error: null });
      return undefined;
    }
    const ctrl = new AbortController();
    setState((prev) => ({ ...prev, loading: true, error: null }));
    const timer = setTimeout(async () => {
      try {
        const res = await client.recall({ query: q, space, limit, reinforce: false }, { signal: ctrl.signal });
        setState({ hits: res.hits ?? [], loading: false, elapsedMs: res.elapsed_ms ?? null, error: null });
      } catch (err) {
        if (err?.name !== 'AbortError') {
          setState((prev) => ({ ...prev, loading: false, error: err }));
        }
      }
    }, debounceMs);
    return () => {
      clearTimeout(timer);
      ctrl.abort();
    };
  }, [client, query, space, limit, debounceMs]);

  return state;
}

/** Mounts a Preact widget cleanly inside a React DOM node with zero reconciliation conflicts. */
function makeReactWidget(PreactComponent, displayName) {
  function ReactBridge(props) {
    const ctx = useContext(ReactMemoryContext);
    const hostRef = useRef(null);
    const { className, style, ...rest } = props;

    useEffect(() => {
      const el = hostRef.current;
      if (!el) return;
      const vnode = ctx && !rest.store && !rest.client && !rest.baseUrl
        ? preactH(MemoryContext.Provider, { value: ctx.store }, preactH(PreactComponent, rest))
        : preactH(PreactComponent, { ...rest, className, style });
      preactRender(vnode, el);
    });

    useEffect(() => {
      const el = hostRef.current;
      return () => {
        if (el) preactRender(null, el);
      };
    }, []);

    if (ctx && !rest.store && !rest.client && !rest.baseUrl) {
      const cls = ['osm-root', ctx.rootClassName, className].filter(Boolean).join(' ');
      return createElement('div', {
        ref: hostRef,
        className: cls,
        'data-osm-theme': rest.theme ?? ctx.theme,
        style: style ?? ctx.rootStyle,
        'data-osm-island': displayName,
      });
    }

    return createElement('div', {
      ref: hostRef,
      'data-osm-island': displayName,
    });
  }
  ReactBridge.displayName = displayName;
  return ReactBridge;
}

export const MemoryStudio = makeReactWidget(W.MemoryStudio, 'MemoryStudio');
export const MemoryMap = makeReactWidget(W.MemoryMap, 'MemoryMap');
export const MemoryAsk = makeReactWidget(W.MemoryAsk, 'MemoryAsk');
export const MemoryList = makeReactWidget(W.MemoryList, 'MemoryList');
export const MemoryCard = makeReactWidget(W.MemoryCard, 'MemoryCard');
export const MemoryReader = makeReactWidget(W.MemoryReader, 'MemoryReader');
export const MemoryComposer = makeReactWidget(W.MemoryComposer, 'MemoryComposer');
export const MemoryAttention = makeReactWidget(W.MemoryAttention, 'MemoryAttention');
export const MemoryDigests = makeReactWidget(W.MemoryDigests, 'MemoryDigests');
export const MemoryRules = makeReactWidget(W.MemoryRules, 'MemoryRules');
export const MemoryEnginePanel = makeReactWidget(W.MemoryEnginePanel, 'MemoryEnginePanel');
export const MemoryModelsPanel = makeReactWidget(W.MemoryModelsPanel, 'MemoryModelsPanel');
export const MemoryConnectPanel = makeReactWidget(W.MemoryConnectPanel, 'MemoryConnectPanel');
export const MemoryHistoryPanel = makeReactWidget(W.MemoryHistoryPanel, 'MemoryHistoryPanel');
export const MemorySpaceSwitcher = makeReactWidget(W.MemorySpaceSwitcher, 'MemorySpaceSwitcher');
export const MemoryCommandPalette = makeReactWidget(W.MemoryCommandPalette, 'MemoryCommandPalette');
export const MemoryChat = makeReactWidget(EW.MemoryChat, 'MemoryChat');
export const MemoryCitationBadge = makeReactWidget(EW.MemoryCitationBadge, 'MemoryCitationBadge');
export const MemoryReferencesDrawer = makeReactWidget(EW.MemoryReferencesDrawer, 'MemoryReferencesDrawer');
export const MemoryPdfViewer = makeReactWidget(EW.MemoryPdfViewer, 'MemoryPdfViewer');
export const MemoryRecallStep = makeReactWidget(EW.MemoryRecallStep, 'MemoryRecallStep');
export const MemoryDocuments = makeReactWidget(EW.MemoryDocuments, 'MemoryDocuments');
export const MemoryIngestQueue = makeReactWidget(EW.MemoryIngestQueue, 'MemoryIngestQueue');
export const MemoryChunkInspector = makeReactWidget(EW.MemoryChunkInspector, 'MemoryChunkInspector');
export const MemoryChunkDebugger = makeReactWidget(EW.MemoryChunkDebugger, 'MemoryChunkDebugger');
export const MemoryImageGallery = makeReactWidget(EW.MemoryImageGallery, 'MemoryImageGallery');
export const MemoryFaqManager = makeReactWidget(EW.MemoryFaqManager, 'MemoryFaqManager');
export const MemoryWikiBrowser = makeReactWidget(EW.MemoryWikiBrowser, 'MemoryWikiBrowser');
export const MemoryConnectorList = makeReactWidget(EW.MemoryConnectorList, 'MemoryConnectorList');
export const MemorySyncLogsDrawer = makeReactWidget(EW.MemorySyncLogsDrawer, 'MemorySyncLogsDrawer');
export const MemoryEmbedConfigurator = makeReactWidget(EW.MemoryEmbedConfigurator, 'MemoryEmbedConfigurator');
export const MemoryEvalPanel = makeReactWidget(EW.MemoryEvalPanel, 'MemoryEvalPanel');
