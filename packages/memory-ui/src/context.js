// Context-driven Preact state bridge for @opensecond/memory-ui.
// Eliminates all global singletons so multiple embedded widgets or full Studios can mount
// independently inside any host application (React, Next.js, Vite, Vue, Astro, standalone).

import { createMemoryClient, createMemoryStore, shallowEqual } from '@opensecond/memory-client';
import {
  createContext,
  html,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
} from './vendor/preact-htm.js';

export const MemoryContext = createContext(null);

export function useMemoryStore() {
  const store = useContext(MemoryContext);
  if (!store) {
    throw new Error('OpenSecond Memory UI components must be rendered inside <MemoryProvider> or given a `client`/`store` prop.');
  }
  return store;
}

export function useMemoryClient() {
  return useMemoryStore().client;
}

export function useMemoryActions() {
  return useMemoryStore().actions;
}

/** Subscribes a Preact component to a selected slice of the scoped MemoryStore. */
export function useMemory(pick) {
  const store = useMemoryStore();
  const [, redraw] = useReducer((n) => n + 1, 0);
  const latest = useRef(null);
  const value = pick(store.get());
  latest.current = { pick, value };
  useLayoutEffect(() => {
    const check = () => {
      if (!shallowEqual(latest.current.pick(store.get()), latest.current.value)) redraw();
    };
    const off = store.subscribe(check);
    check();
    return off;
  }, [store]);
  return value;
}

function resolveSystemTheme(standalone = false) {
  if (typeof window === 'undefined') return 'light';
  if (standalone && typeof document !== 'undefined') {
    const dt = document.documentElement?.dataset?.theme;
    if (dt === 'dark' || dt === 'light') return dt;
  }
  if (typeof window.matchMedia !== 'function') return 'light';
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

/**
 * Provides an isolated `MemoryStore` and scoped `.osm-root` styling boundary to all descendant
 * `@opensecond/memory-ui` components.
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
  standalone = false,
  className = '',
  style = undefined,
  onSelectMemory = null,
  onSpaceChange = null,
  onNavigate = null,
  onUnauthorized = null,
  onToast = null,
  children,
}) {
  const [sysTheme, setSysTheme] = useState(() => resolveSystemTheme(standalone));
  const [localTheme, setLocalTheme] = useState(null);

  useEffect(() => {
    setLocalTheme(null);
  }, [theme]);

  useEffect(() => {
    if (theme !== 'auto' || typeof window === 'undefined') return undefined;
    const onChange = () => setSysTheme(resolveSystemTheme(standalone));
    const mq = typeof window.matchMedia === 'function' ? window.matchMedia('(prefers-color-scheme: dark)') : null;
    mq?.addEventListener?.('change', onChange);
    if (standalone) window.addEventListener('osm:theme', onChange);
    onChange();
    return () => {
      mq?.removeEventListener?.('change', onChange);
      if (standalone) window.removeEventListener('osm:theme', onChange);
    };
  }, [theme, standalone]);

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

  // Expose scoped theme toggle on store instance so Studio ThemeButton works without mutating <html>
  // unless running in standalone mode.
  useEffect(() => {
    store.toggleTheme = () => {
      if (standalone && typeof window !== 'undefined' && window.osmTheme?.toggle) {
        window.osmTheme.toggle();
      } else {
        setLocalTheme((prev) => ((prev ?? resolvedTheme) === 'dark' ? 'light' : 'dark'));
      }
      store.bumpTheme();
    };
    store.getTheme = () => resolvedTheme;
  }, [store, resolvedTheme, standalone]);

  // Sync controlled `space` prop when supplied by host app.
  useEffect(() => {
    if (space !== undefined && store.get().space !== space) {
      store.set({ space });
    }
  }, [store, space]);

  // Bump canvas theme whenever resolvedTheme changes.
  useEffect(() => {
    store.bumpTheme();
  }, [store, resolvedTheme]);

  // Start & load owned store; dispose cleanly on unmount.
  useEffect(() => {
    if (!ownedStore) return undefined;
    ownedStore.start();
    ownedStore.load();
    return () => ownedStore.dispose();
  }, [ownedStore]);

  const rootCls = `osm-root${standalone ? ' osm-standalone' : ''}${className ? ` ${className}` : ''}`;

  return html`<${MemoryContext.Provider} value=${store}>
    <div class=${rootCls} data-osm-theme=${resolvedTheme} style=${style}>
      ${children}
    </div>
  </${MemoryContext.Provider}>`;
}

/**
 * Wraps a standalone widget so callers can pass EITHER an ancestor `<MemoryProvider>` OR direct
 * `store`/`client`/`baseUrl` props on the widget itself.
 */
export function MaybeProvider({
  store,
  client,
  baseUrl,
  token,
  getToken,
  headers,
  space,
  initialSpace,
  lockedSpace,
  initialPage,
  routing,
  pollIntervalMs,
  persist,
  storagePrefix,
  readonly,
  theme,
  standalone,
  className,
  style,
  onSelectMemory,
  onSpaceChange,
  onNavigate,
  onUnauthorized,
  onToast,
  children,
}) {
  const existing = useContext(MemoryContext);
  if (existing && !store && !client && !baseUrl) {
    return html`${children}`;
  }
  return html`<${MemoryProvider}
    store=${store}
    client=${client}
    baseUrl=${baseUrl}
    token=${token}
    getToken=${getToken}
    headers=${headers}
    space=${space}
    initialSpace=${initialSpace}
    lockedSpace=${lockedSpace}
    initialPage=${initialPage}
    routing=${routing}
    pollIntervalMs=${pollIntervalMs}
    persist=${persist}
    storagePrefix=${storagePrefix}
    readonly=${readonly}
    theme=${theme}
    standalone=${standalone}
    className=${className}
    style=${style}
    onSelectMemory=${onSelectMemory}
    onSpaceChange=${onSpaceChange}
    onNavigate=${onNavigate}
    onUnauthorized=${onUnauthorized}
    onToast=${onToast}
  >${children}</${MemoryProvider}>`;
}
