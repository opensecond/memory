// @opensecond/memory-ui/launcher
// Zero-dependency floating launcher & inline mount supporting short-lived `ems_` session exchange
// with automatic 80% TTL token refresh.

/**
 * Mounts a floating OpenSecond Memory assistant button + slide-over panel into `target`.
 *
 * @param {object} options
 * @param {string} options.baseUrl - Base URL of the OpenSecond Memory server.
 * @param {string} [options.channel='default'] - Embed channel ID.
 * @param {string} [options.space='personal'] - Target Space name.
 * @param {string} [options.tokenEndpoint] - Optional host endpoint returning `{ token, expires_at, refresh_at }`.
 * @param {string} [options.token] - Static bearer or `ems_` session token when not exchanging.
 * @param {string} [options.label='Ask Memory'] - Launcher button label.
 * @param {HTMLElement} [options.target=document.body] - Container element.
 */
export function mountMemoryLauncher(options = {}) {
  if (typeof document === 'undefined') return { unmount() {} };
  const {
    baseUrl = '',
    channel = 'default',
    space = 'personal',
    tokenEndpoint = '',
    token: initialToken = '',
    label = 'Ask Memory',
    target = document.body,
  } = options;

  let activeToken = initialToken;
  let refreshTimer = null;
  let open = false;

  async function refreshSession() {
    if (!tokenEndpoint) return;
    try {
      const res = await fetch(tokenEndpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ channel, space }),
      });
      if (!res.ok) return;
      const grant = await res.json();
      if (grant?.token) {
        activeToken = grant.token;
        const nowSec = Math.floor(Date.now() / 1000);
        const delaySec = Math.max(30, (grant.refresh_at ?? nowSec + 720) - nowSec);
        refreshTimer = setTimeout(refreshSession, delaySec * 1000);
      }
    } catch {
      // Retry conservatively on transient network error
      refreshTimer = setTimeout(refreshSession, 60_000);
    }
  }

  const host = document.createElement('div');
  host.setAttribute('data-osm-launcher', channel);
  const shadow = host.attachShadow({ mode: 'open' });

  const style = document.createElement('style');
  style.textContent = `
    .btn { position: fixed; right: 20px; bottom: 20px; z-index: 2147483000; padding: 11px 16px;
      border-radius: 999px; border: none; background: #18181b; color: #fff; font: 600 13px system-ui, sans-serif;
      cursor: pointer; box-shadow: 0 10px 24px rgba(0,0,0,0.22); }
    .drawer { position: fixed; right: 20px; bottom: 72px; z-index: 2147483000; width: min(400px, calc(100vw - 32px));
      height: 520px; background: #fff; color: #111827; border-radius: 14px; border: 1px solid rgba(0,0,0,0.12);
      box-shadow: 0 20px 50px rgba(0,0,0,0.22); display: none; flex-direction: column; overflow: hidden; font-family: system-ui, sans-serif; }
    .drawer.open { display: flex; }
    .head { display: flex; justify-content: space-between; align-items: center; padding: 12px 14px; border-bottom: 1px solid rgba(0,0,0,0.08); font-weight: 700; font-size: 14px; }
    .log { flex: 1; overflow-y: auto; padding: 12px; display: flex; flex-direction: column; gap: 8px; font-size: 13px; }
    .msg { padding: 8px 10px; border-radius: 10px; white-space: pre-wrap; }
    .msg.u { background: #eff6ff; align-self: flex-end; }
    .msg.a { background: #f4f4f5; align-self: flex-start; }
    .bar { display: flex; gap: 6px; padding: 10px; border-top: 1px solid rgba(0,0,0,0.08); }
    .bar input { flex: 1; padding: 8px 10px; border-radius: 8px; border: 1px solid #d4d4d8; font-size: 13px; }
    .bar button { padding: 8px 12px; border-radius: 8px; border: none; background: #2563eb; color: #fff; font-weight: 600; cursor: pointer; }
  `;

  const drawer = document.createElement('div');
  drawer.className = 'drawer';
  drawer.innerHTML = `
    <div class="head"><span>OpenSecond Memory · ${space}</span><button type="button" class="close" style="background:none;border:none;cursor:pointer;font-size:16px;">×</button></div>
    <div class="log"></div>
    <form class="bar"><input placeholder="Ask grounded knowledge…" /><button type="submit">Send</button></form>
  `;

  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'btn';
  btn.textContent = label;
  btn.addEventListener('click', () => {
    open = !open;
    drawer.classList.toggle('open', open);
    if (open && !activeToken && tokenEndpoint) refreshSession();
  });
  drawer.querySelector('.close').addEventListener('click', () => {
    open = false;
    drawer.classList.remove('open');
  });

  const log = drawer.querySelector('.log');
  const form = drawer.querySelector('form');
  const input = drawer.querySelector('input');

  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const q = input.value.trim();
    if (!q) return;
    input.value = '';
    const uDiv = document.createElement('div');
    uDiv.className = 'msg u';
    uDiv.textContent = q;
    log.appendChild(uDiv);

    const aDiv = document.createElement('div');
    aDiv.className = 'msg a';
    aDiv.textContent = 'Searching…';
    log.appendChild(aDiv);
    log.scrollTop = log.scrollHeight;

    try {
      const headers = { 'Content-Type': 'application/json' };
      if (activeToken) headers.Authorization = `Bearer ${activeToken}`;
      const res = await fetch(`${baseUrl.replace(/\/$/, '')}/v1/chat/completions`, {
        method: 'POST',
        headers,
        body: JSON.stringify({ model: `space:${space}`, messages: [{ role: 'user', content: q }] }),
      });
      const data = await res.json();
      aDiv.textContent = data?.choices?.[0]?.message?.content || data?.error || 'No answer returned.';
    } catch (err) {
      aDiv.textContent = `Request failed: ${err.message}`;
    }
    log.scrollTop = log.scrollHeight;
  });

  shadow.append(style, drawer, btn);
  target.appendChild(host);
  if (tokenEndpoint) refreshSession();

  return {
    unmount() {
      if (refreshTimer) clearTimeout(refreshTimer);
      host.remove();
    },
  };
}

// Auto-boot when loaded via `<script type="module" src=".../launcher.js" data-channel="...">`.
if (typeof document !== 'undefined') {
  const script = document.currentScript || document.querySelector('script[data-channel][data-base-url]');
  if (script?.dataset?.baseUrl) {
    mountMemoryLauncher({
      baseUrl: script.dataset.baseUrl,
      channel: script.dataset.channel || 'default',
      space: script.dataset.space || 'personal',
      tokenEndpoint: script.dataset.tokenEndpoint || '',
      label: script.dataset.label || 'Ask Memory',
    });
  }
}
