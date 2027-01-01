// Headless HTTP + custom pluggable MemoryTransport client for opensecond-memory.

export class ApiError extends Error {
  /**
   * @param {string} message
   * @param {number} status
   */
  constructor(message, status) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }

  get offline() {
    return this.status === 0;
  }

  get locked() {
    return this.status === 401;
  }
}

function explain(message, status) {
  if (status === 403 && /read-?only/i.test(message ?? '')) {
    return 'This memory is open for reading only.';
  }
  return message
    ? message.charAt(0).toUpperCase() + message.slice(1)
    : `The memory service answered with an error (${status}).`;
}

/**
 * Builds an HTTP [`MemoryTransport`] targeting any `opensecond-memory` server (same-origin
 * standalone binary, local daemon, Tailscale proxy, or CORS-enabled enterprise deployment).
 *
 * @param {{
 *   baseUrl?: string;
 *   token?: string;
 *   getToken?: () => string | null | undefined | Promise<string | null | undefined>;
 *   headers?: Record<string, string> | (() => Record<string, string> | Promise<Record<string, string>>);
 *   credentials?: RequestCredentials;
 *   fetch?: typeof fetch;
 *   tokenStorageKey?: string | null;
 * }} [options]
 */
export function createHttpTransport(options = {}) {
  const baseUrl = (options.baseUrl ?? '').replace(/\/+$/, '');
  const fetchImpl = options.fetch ?? globalThis.fetch?.bind(globalThis);
  const credentials = options.credentials;
  const tokenStorageKey = options.tokenStorageKey ?? null;

  let storedToken = (options.token ?? '').trim();
  if (!storedToken && tokenStorageKey && typeof sessionStorage !== 'undefined') {
    try {
      storedToken = sessionStorage.getItem(tokenStorageKey) ?? '';
    } catch {
      // Storage unavailable in restricted frames.
    }
  }

  function setToken(value) {
    storedToken = (value ?? '').trim();
    if (tokenStorageKey && typeof sessionStorage !== 'undefined') {
      try {
        if (storedToken) sessionStorage.setItem(tokenStorageKey, storedToken);
        else sessionStorage.removeItem(tokenStorageKey);
      } catch {
        // Ignore storage write errors in private windows.
      }
    }
  }

  async function resolveToken() {
    if (typeof options.getToken === 'function') {
      const dynamic = await options.getToken();
      if (dynamic) return String(dynamic).trim();
    }
    return storedToken;
  }

  async function request(path, opts = {}) {
    if (!fetchImpl) {
      throw new ApiError('No fetch implementation available.', 0);
    }
    const method = opts.method ?? (opts.body === undefined ? 'GET' : 'POST');
    const cleanPath = String(path).replace(/^\/+/, '');
    const url = cleanPath === 'health'
      ? `${baseUrl}/health`
      : `${baseUrl}/api/${cleanPath}`;

    const extraHeaders = typeof options.headers === 'function'
      ? await options.headers()
      : (options.headers ?? {});
    const headers = { ...extraHeaders };
    const tok = await resolveToken();
    if (tok && !headers.Authorization && !headers.authorization) {
      headers.Authorization = `Bearer ${tok}`;
    }
    if (opts.body !== undefined) {
      headers['Content-Type'] = 'application/json';
    }

    let res;
    try {
      res = await fetchImpl(url, {
        method,
        headers,
        body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
        signal: opts.signal,
        ...(credentials ? { credentials } : {}),
      });
    } catch (err) {
      if (err && err.name === 'AbortError') throw err;
      throw new ApiError('The memory service is not answering.', 0);
    }

    if (!res.ok) {
      const detail = await res.json().catch(() => ({}));
      throw new ApiError(explain(detail.error, res.status), res.status);
    }
    return res.json();
  }

  return {
    baseUrl,
    request,
    setToken,
  };
}

/**
 * Creates a typed client over any [`MemoryTransport`] (HTTP or custom host BFF/IPC adapter).
 */
export function createMemoryClient(transportOrOptions = {}) {
  const transport = typeof transportOrOptions.request === 'function'
    ? transportOrOptions
    : typeof transportOrOptions.transport?.request === 'function'
      ? transportOrOptions.transport
      : createHttpTransport(transportOrOptions);

  const req = (path, body, opts = {}) => transport.request(path, { ...opts, body });

  return {
    transport,
    request: req,
    setToken(value) {
      transport.setToken?.(value);
    },
    health: (opts) => req('health', undefined, opts),
    pulse: (opts) => req('pulse', undefined, opts),
    overview: (space, opts) =>
      req(space ? `overview?space=${encodeURIComponent(space)}` : 'overview', undefined, opts),
    spaces: (opts) => req('spaces', undefined, opts),
    map: (space, opts) =>
      req(space ? `map?space=${encodeURIComponent(space)}` : 'map', undefined, opts),
    graph: (space, opts) =>
      req(space ? `graph?space=${encodeURIComponent(space)}` : 'graph', undefined, opts),
    facts: ({ space, status = 'live', limit = 5000 } = {}, opts) => {
      const q = new URLSearchParams();
      if (space) q.set('space', space);
      if (status) q.set('status', status);
      if (limit) q.set('limit', String(limit));
      return req(`facts?${q.toString()}`, undefined, opts);
    },
    remember: (payload, opts) => req('facts', payload, opts),
    factTrail: ({ space, fact_id }, opts) =>
      req(`facts/trail?space=${encodeURIComponent(space)}&fact_id=${encodeURIComponent(fact_id)}`, undefined, opts),
    reviseFact: (payload, opts) => req('facts/revise', payload, opts),
    pinFact: (payload, opts) => req('facts/pin', payload, opts),
    forgetFact: (payload, opts) => req('forget', payload, opts),
    review: (payload, opts) => req('review', payload, opts),
    recall: (payload, opts) => req('recall', payload, opts),
    ingest: (payload, opts) => req('ingest', payload, opts),
    link: (payload, opts) => req('graph/link', payload, opts),
    unlink: (payload, opts) => req('graph/unlink', payload, opts),
    lessons: (space, opts) =>
      req(space ? `lessons?space=${encodeURIComponent(space)}` : 'lessons', undefined, opts),
    addLesson: (payload, opts) => req('lessons', payload, opts),
    promoteLesson: (payload, opts) => req('lessons/promote', payload, opts),
    dropLesson: (payload, opts) => req('lessons/drop', payload, opts),
    lessonFeedback: (payload, opts) => req('lessons/feedback', payload, opts),
    matchPlaybooks: (payload, opts) => req('lessons/match', payload, opts),
    forgetLesson: (payload, opts) => req('lessons/forget', payload, opts),
    feedback: (payload, opts) => req('feedback', payload, opts),
    feedbackStats: (space, opts) =>
      req(space ? `feedback/stats?space=${encodeURIComponent(space)}` : 'feedback/stats', undefined, opts),
    conflicts: (space, opts) =>
      req(space ? `conflicts?space=${encodeURIComponent(space)}` : 'conflicts', undefined, opts),
    resolveConflict: (payload, opts) => req('conflicts/resolve', payload, opts),
    history: ({ space, limit = 100 } = {}, opts) => {
      const q = new URLSearchParams();
      if (space) q.set('space', space);
      if (limit) q.set('limit', String(limit));
      return req(`history?${q.toString()}`, undefined, opts);
    },
    modules: (opts) => req('modules', undefined, opts),
    setModuleMode: (payload, opts) => req('modules/mode', payload, opts),
    modelsHealth: (opts) => req('models/health', undefined, opts),
    rollups: (space, opts) =>
      req(space ? `rollups?space=${encodeURIComponent(space)}` : 'rollups', undefined, opts),
    consolidate: (payload, opts) => req('consolidate', payload, opts),
    setup: (opts) => req('setup', undefined, opts),
    getSwitch: (opts) => req('switch', undefined, opts),
    setSwitch: (enabled, opts) => req('switch', { enabled: Boolean(enabled) }, opts),
  };
}
