import { html, render } from '../vendor/preact-htm.js';
import { Atlas } from './pages/atlas.js';
import { Gate } from './pages/gate.js';
import { Digests, Memories, Rules } from './pages/memories.js';
import { Room } from './pages/room.js';
import { Start } from './pages/start.js';
import { keepFresh, load, use, watchRoute } from './state.js';
import { Shell } from './ui/shell.js';

const PAGES = { start: Start, memories: Memories, rules: Rules, digests: Digests, map: Atlas, connect: Room, engine: Room, history: Room };

function App() {
  const { known, phase, page } = use((s) => ({ known: Boolean(s.health), phase: s.phase, page: s.route.page }));
  if (phase === 'locked' || !known) return html`<${Gate} />`;
  return html`<${Shell}><${PAGES[page]} /><//>`;
}

watchRoute();
render(html`<${App} />`, document.getElementById('app'));
load();
keepFresh();
