// Local models: a quiet offer until somebody sets one up, then their live health and the pill in the header.

import { useMemory, useMemoryStore } from '../context.js';
import { html, useEffect, useState } from '../../../vendor/preact-htm.js';
import { Icon } from './bits.js';

const STATUS_META = {
  ready: { label: 'Ready', tone: 'good' },
  loading: { label: 'Loading', tone: 'warn' },
  unreachable: { label: 'Unreachable', tone: 'bad' },
  downloaded: { label: 'Downloaded', tone: 'warn' },
  missing: { label: 'Not downloaded', tone: 'dim' },
};

function statusOf(item) {
  return STATUS_META[item?.status] ?? STATUS_META.missing;
}

/** Nobody has set up a model yet. That's fine, words and links need none, so nothing may look broken. */
export function noModelsYet(report) {
  return Boolean(report) && (report.models ?? []).every((m) => !m.configured && !m.downloaded);
}

function CopyLine({ label, text }) {
  const store = useMemoryStore();
  const [done, setDone] = useState(false);
  const take = async () => {
    if (!(await store.actions.copy(text))) return;
    setDone(true);
    setTimeout(() => setDone(false), 1600);
  };
  return html`<div class="model-cmd">
    <div class="model-cmd-head">
      <span>${label}</span>
      <button type="button" class="btn small quiet" onClick=${take}>
        <${Icon} name=${done ? 'check' : 'copy'} size=${14} />${done ? 'Copied' : 'Copy'}
      </button>
    </div>
    <pre tabindex="0">${text}</pre>
  </div>`;
}

/** Compact header indicator showing how many local models are healthy. Only for people who use them. */
export function ModelsPill({ onClick }) {
  const store = useMemoryStore();
  const { report, page } = useMemory((s) => ({
    report: s.modelsHealth,
    page: s.route.page,
  }));
  if (!report || noModelsYet(report)) return null;
  const ready = report.ready_count ?? 0;
  const total = report.required_count ?? 0;
  const hasBad = (report.models ?? []).some((m) => m.required && m.status === 'unreachable');
  const tone = report.all_ready ? 'good' : hasBad ? 'bad' : 'warn';
  const summary = (report.models ?? [])
    .filter((m) => m.required)
    .map((m) => `${m.label}: ${statusOf(m).label}`)
    .join(' · ');

  return html`<a
    class="models-pill"
    data-tone=${tone}
    href=${store.linkTo('engine')}
    onClick=${onClick}
    aria-current=${page === 'engine' ? 'page' : undefined}
    title=${`Local models — ${summary}`}
  >
    <span class="lamp" data-tone=${tone}></span>
    <span>${ready}/${total}<span class="models-pill-unit"> models</span></span>
  </a>`;
}

/** For a first visit: one closed line that says what the models add and that nobody needs them. */
export function ModelsOffer() {
  const report = useMemory((s) => s.modelsHealth);
  if (!report) return null;
  if (!noModelsYet(report)) return html`<${ModelsHealthPanel} title="Local models" />`;
  return html`<details class="models-offer">
    <summary>
      <span class="models-offer-text">
        <b>Find things said in other words</b><span class="model-tag">Optional</span>
        <small>With three small AI models that run on your own computer. Everything works without them.</small>
      </span>
      <${Icon} name="down" size=${18} />
    </summary>
    <${ModelsHealthPanel} compact bare title="Local models" />
  </details>`;
}

/** Full live health checklist for the local models. */
export function ModelsHealthPanel({ compact = false, bare = false, title = 'Local models' }) {
  const store = useMemoryStore();
  const report = useMemory((s) => s.modelsHealth);
  const [checking, setChecking] = useState(false);
  const [expanded, setExpanded] = useState(() => new Set());

  useEffect(() => {
    if (!report && store.client.modelsHealth) {
      store.actions.refreshModels?.();
    }
  }, [store, report]);

  const refresh = async () => {
    setChecking(true);
    try {
      await store.actions.refreshModels?.();
    } finally {
      setChecking(false);
    }
  };

  const toggle = (id) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  if (!report) {
    return html`<section class="models-panel" aria-label=${title}>
      <div class="models-head">
        <div>
          <h2>${title}</h2>
          <p class="fine">Checking local model endpoints…</p>
        </div>
      </div>
    </section>`;
  }

  const models = report.models ?? [];
  const ready = report.ready_count ?? 0;
  const total = report.required_count ?? 0;
  const allReady = Boolean(report.all_ready);
  const hasBad = models.some((m) => m.required && m.status === 'unreachable');
  const unused = noModelsYet(report);
  const summaryTone = allReady ? 'good' : hasBad ? 'bad' : 'warn';

  return html`<section class=${`models-panel ${compact ? 'is-compact' : ''}`} aria-label=${title}>
    ${!bare && html`<div class="models-head">
      <div class="models-head-info">
        <div class="models-title-row">
          <h2>${title}</h2>
          ${unused
            ? html`<span class="models-badge">Optional</span>`
            : html`<span class="models-badge" data-tone=${summaryTone}>
              <span class="lamp" data-tone=${summaryTone}></span>
              ${allReady ? `All ${ready}/${total} ready` : `${ready}/${total} ready`}
            </span>`}
        </div>
        <p class="fine">
          ${allReady
            ? 'All of them are running and answering.'
            : unused
              ? 'Everything works without them. With them, I also find what was said in other words or in another language.'
              : 'Some of them aren’t running yet. Until they do, I find less of what was said in other words.'}
        </p>
      </div>
      <button type="button" class="btn line small" disabled=${checking} onClick=${refresh}>
        ${checking ? 'Checking…' : 'Check again'}
      </button>
    </div>`}

    <ul class="models-grid">
      ${models.map((item) => {
        const meta = statusOf(item);
        const showCommands = expanded.has(item.id) !== (!compact && !unused && item.status !== 'ready');
        const activeName = item.configured_model || item.recommended_model;
        return html`<li class="model-card" key=${item.id} data-status=${item.status} data-tone=${meta.tone}>
          <div class="model-card-top">
            <span class="lamp" data-tone=${meta.tone}></span>
            <div class="model-card-title">
              <b>${item.label}</b>
              <span class="model-status" data-tone=${meta.tone}>
                ${meta.label}${typeof item.latency_ms === 'number' ? ` · ${item.latency_ms} ms` : ''}
              </span>
            </div>
            ${!item.required && html`<span class="model-tag">Optional</span>`}
          </div>

          <p class="model-role">${item.role}</p>

          <div class="model-meta">
            <code title=${item.filename}>${activeName}</code>
            <span>${item.size_label}</span>
            ${item.endpoint && html`<code class="model-endpoint" title=${item.endpoint}>${item.endpoint}</code>`}
          </div>

          ${item.status !== 'missing' && html`<p class="model-detail">${item.detail}</p>`}

          <div class="model-actions">
            <a class="inline" href=${item.repo_url} target="_blank" rel="noopener noreferrer">Model card</a>
            <button type="button" class="inline" onClick=${() => toggle(item.id)}>
              ${showCommands ? 'Hide setup' : 'Setup & run'}
            </button>
          </div>

          ${showCommands && html`<div class="model-setup">
            ${!item.downloaded && html`<${CopyLine} label=${`Download (${item.size_label})`} text=${item.install_command} />`}
            <${CopyLine} label="Run local server" text=${item.run_command} />
            <${CopyLine} label="Connect flag" text=${item.cli_flag} />
          </div>`}
        </li>`;
      })}
    </ul>

    ${!allReady && report.install_all_command && html`<div class="models-footer">
      <${CopyLine} label="Download all of them (checked by SHA-256)" text=${report.install_all_command} />
      ${report.update_command && html`<${CopyLine} label="Update the program and the models" text=${report.update_command} />`}
    </div>`}

    ${allReady && !compact && report.update_command && html`<details class="models-updates">
      <summary>Update the program and the models</summary>
      <${CopyLine} label="Check and apply updates" text=${report.update_command} />
    </details>`}
  </section>`;
}
