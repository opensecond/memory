// Framework-agnostic Web Components (<opensecond-memory-*>) for Vue, Svelte, Astro, Angular,
// Electron, or plain HTML host applications.

import { createMemoryClient, createMemoryStore } from '@opensecond/memory-client';
import * as W from './widgets.js';
import * as EW from './enterprise_widgets.js';
import { h, render } from './vendor/preact-htm.js';

const OBSERVED = ['base-url', 'token', 'space', 'locked-space', 'theme', 'height', 'hide-header', 'hide-settings', 'placeholder', 'readonly'];

function defineMemoryElement(tagName, Widget, extraProps = () => ({})) {
  if (typeof customElements === 'undefined' || customElements.get(tagName)) return;

  class MemoryElement extends HTMLElement {
    static get observedAttributes() {
      return OBSERVED;
    }

    constructor() {
      super();
      this._client = null;
      this._store = null;
      this._mount = null;
    }

    set client(value) {
      this._client = value;
      this._rebuild();
    }

    get client() {
      return this._client;
    }

    set store(value) {
      this._store = value;
      this._render();
    }

    get store() {
      return this._store;
    }

    connectedCallback() {
      const useShadow = this.hasAttribute('shadow-dom');
      const root = useShadow ? (this.shadowRoot ?? this.attachShadow({ mode: 'open' })) : this;
      if (!this._mount) {
        this._mount = document.createElement('div');
        root.appendChild(this._mount);
      }
      this._render();
    }

    attributeChangedCallback() {
      if (this.isConnected) this._render();
    }

    disconnectedCallback() {
      if (this._mount) render(null, this._mount);
      if (this._ownedStore) {
        this._ownedStore.dispose();
        this._ownedStore = null;
      }
    }

    _rebuild() {
      if (this._ownedStore) {
        this._ownedStore.dispose();
        this._ownedStore = null;
      }
      if (this.isConnected) this._render();
    }

    _render() {
      if (!this._mount) return;
      const baseUrl = this.getAttribute('base-url') ?? '';
      const token = this.getAttribute('token') ?? '';
      const space = this.getAttribute('space') ?? undefined;
      const lockedSpace = this.getAttribute('locked-space') ?? null;
      const theme = this.getAttribute('theme') ?? 'auto';
      const readonly = this.hasAttribute('readonly');

      const emit = (name, detail) =>
        this.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));

      let activeStore = this._store;
      if (!activeStore) {
        if (!this._ownedStore) {
          const client = this._client ?? createMemoryClient({ baseUrl, token });
          this._ownedStore = createMemoryStore(client, {
            initialSpace: space ?? null,
            lockedSpace,
            routing: 'memory',
            readonly,
            onSelectMemory: (id) => emit('osm-select', { id }),
            onSpaceChange: (sp) => emit('osm-space-change', { space: sp }),
            onNavigate: (route) => emit('osm-navigate', route),
            onUnauthorized: () => emit('osm-error', { status: 401 }),
          });
          this._ownedStore.start();
          this._ownedStore.load();
        }
        activeStore = this._ownedStore;
      }

      const props = {
        store: activeStore,
        space,
        lockedSpace,
        theme,
        readonly,
        hideHeader: this.hasAttribute('hide-header'),
        hideSettings: this.hasAttribute('hide-settings'),
        ...extraProps(this, emit),
      };
      render(h(Widget, props), this._mount);
    }
  }

  customElements.define(tagName, MemoryElement);
}

/** Registers all `<opensecond-memory-*>` custom elements in the browser's `customElements` registry. */
export function registerMemoryElements() {
  defineMemoryElement('opensecond-memory-studio', W.MemoryStudio);
  defineMemoryElement('opensecond-memory-map', W.MemoryMap, (el, emit) => ({
    height: el.getAttribute('height') ?? '420px',
    onSelect: (memory) => emit('osm-select', { id: memory.id, memory }),
    onSelectSpace: (space) => emit('osm-space-change', { space }),
  }));
  defineMemoryElement('opensecond-memory-ask', W.MemoryAsk, (el, emit) => ({
    placeholder: el.getAttribute('placeholder') ?? undefined,
    onSelectHit: (memory) => emit('osm-select', { id: memory.id, memory }),
  }));
  defineMemoryElement('opensecond-memory-list', W.MemoryList, (_el, emit) => ({
    onSelect: (memory) => emit('osm-select', { id: memory.id, memory }),
  }));
  defineMemoryElement('opensecond-memory-engine', W.MemoryEnginePanel);
  defineMemoryElement('opensecond-memory-chat', EW.MemoryChat);
  defineMemoryElement('opensecond-memory-documents', EW.MemoryDocuments);
  defineMemoryElement('opensecond-memory-faq', EW.MemoryFaqManager);
  defineMemoryElement('opensecond-memory-wiki', EW.MemoryWikiBrowser);
  defineMemoryElement('opensecond-memory-connectors', EW.MemoryConnectorList);
  defineMemoryElement('opensecond-memory-eval', EW.MemoryEvalPanel);
}

// Auto-register when imported in a browser context.
if (typeof window !== 'undefined' && typeof customElements !== 'undefined') {
  registerMemoryElements();
}
