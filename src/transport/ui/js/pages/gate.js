// What stands in front of the memory: a locked door, or a service that is not running.

import { html, useState } from '../../vendor/preact-htm.js';
import { setToken } from '../api.js';
import { get, load, use } from '../state.js';
import { Icon, Mark } from '../ui/bits.js';

export function Gate() {
  const phase = use((s) => s.phase);
  if (phase === 'loading') return html`<div class="gate" data-quiet="true"><${Mark} size=${44} /></div>`;
  return html`<main class="gate">${phase === 'locked' ? html`<${Door} />` : html`<${Asleep} />`}</main>`;
}

function Door() {
  const [token, set] = useState('');
  const [wrong, setWrong] = useState(false);
  const open = async (e) => {
    e.preventDefault();
    setToken(token);
    setWrong(false);
    await load();
    setWrong(get().phase === 'locked');
  };
  return html`<form class="gate-card" onSubmit=${open}>
    <${Mark} size=${44} />
    <h1>This memory is locked</h1>
    <p>Paste the token it was started with. It stays in this tab only.</p>
    <input type="password" autofocus autocomplete="current-password" placeholder="Token" aria-label="Token" aria-invalid=${wrong}
      value=${token} onInput=${(e) => { set(e.currentTarget.value); setWrong(false); }} />
    ${wrong && html`<p class="wrong" role="alert">That token does not open it.</p>`}
    <button type="submit" class="btn" disabled=${!token.trim()}>Unlock</button>
  </form>`;
}

const Asleep = () => html`<div class="gate-card">
  <${Mark} size=${44} />
  <h1>The memory is asleep</h1>
  <p>Nothing answered at this address. Start the service and this page opens by itself.</p>
  <pre><code>opensecond-memory ui</code></pre>
  <button type="button" class="btn line" onClick=${load}><${Icon} name="arrow" size=${16} /> Try now</button>
</div>`;
