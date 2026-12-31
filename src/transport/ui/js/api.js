// Talks to the memory service that served this page.

const TOKEN = 'osm_token';

export class ApiError extends Error {
  constructor(message, status) {
    super(message);
    this.status = status;
  }
  get offline() {
    return this.status === 0;
  }
  get locked() {
    return this.status === 401;
  }
}

let token = read();

function read() {
  try {
    return sessionStorage.getItem(TOKEN) ?? '';
  } catch {
    return '';
  }
}

/** Remembers the access token until this tab closes. */
export function setToken(value) {
  token = value.trim();
  try {
    if (token) sessionStorage.setItem(TOKEN, token);
    else sessionStorage.removeItem(TOKEN);
  } catch {
    // Private windows may refuse storage; the token then lives as long as the page.
  }
}

/** Reads `/api/{path}`, or posts to it when a body is given. */
export async function api(path, body, { signal } = {}) {
  const headers = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  let res;
  try {
    res = await fetch(`/api/${path}`, {
      method: body === undefined ? 'GET' : 'POST',
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      signal,
    });
  } catch (err) {
    if (err.name === 'AbortError') throw err;
    throw new ApiError('The memory service is not answering.', 0);
  }
  if (!res.ok) {
    const detail = await res.json().catch(() => ({}));
    throw new ApiError(explain(detail.error, res.status), res.status);
  }
  return res.json();
}

function explain(message, status) {
  if (status === 403 && /read-?only/i.test(message ?? '')) return 'This memory is open for reading only.';
  return message ? message.charAt(0).toUpperCase() + message.slice(1) : `The memory service answered with an error (${status}).`;
}
