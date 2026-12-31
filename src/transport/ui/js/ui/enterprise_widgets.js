// Enterprise composable UI widgets for @opensecond/memory-ui.
// Every widget is CSS-isolated inside `.osm-root` using `--osm-*` tokens and works both inside
// a shared <MemoryProvider> and standalone with `baseUrl`/`token` props.

import { MaybeProvider, useMemory } from './context.js';
import { html, useEffect, useMemo, useState } from '../../vendor/preact-htm.js';

const boxStyle = {
  border: '1px solid var(--osm-border, rgba(128,128,128,0.22))',
  borderRadius: '12px',
  padding: '16px',
  background: 'var(--osm-surface, var(--osm-bg, #fff))',
  color: 'var(--osm-fg, inherit)',
  fontFamily: 'var(--osm-font-sans, system-ui, sans-serif)',
};

const subtleStyle = {
  fontSize: '12px',
  opacity: 0.72,
};

const badgeStyle = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: '4px',
  padding: '2px 8px',
  borderRadius: '999px',
  fontSize: '11px',
  fontWeight: 600,
  background: 'var(--osm-accent-soft, rgba(59,130,246,0.14))',
  color: 'var(--osm-accent, #2563eb)',
  cursor: 'pointer',
  border: 'none',
};

const btnStyle = {
  padding: '7px 12px',
  borderRadius: '8px',
  border: '1px solid var(--osm-border, rgba(128,128,128,0.28))',
  background: 'var(--osm-accent, #2563eb)',
  color: '#fff',
  fontSize: '13px',
  fontWeight: 600,
  cursor: 'pointer',
};

const ghostBtnStyle = {
  padding: '6px 10px',
  borderRadius: '8px',
  border: '1px solid var(--osm-border, rgba(128,128,128,0.28))',
  background: 'transparent',
  color: 'var(--osm-fg, inherit)',
  fontSize: '12px',
  cursor: 'pointer',
};

const inputStyle = {
  width: '100%',
  boxSizing: 'border-box',
  padding: '8px 10px',
  borderRadius: '8px',
  border: '1px solid var(--osm-border, rgba(128,128,128,0.28))',
  background: 'var(--osm-bg, transparent)',
  color: 'var(--osm-fg, inherit)',
  fontSize: '13px',
};

async function apiFetch(baseUrl, token, path, options = {}) {
  const headers = { 'Content-Type': 'application/json', ...(options.headers || {}) };
  if (token) headers.Authorization = `Bearer ${token}`;
  const res = await fetch(`${(baseUrl || '').replace(/\/$/, '')}${path}`, {
    ...options,
    headers,
  });
  const text = await res.text();
  let data = null;
  try {
    data = JSON.parse(text);
  } catch {
    data = { raw: text };
  }
  if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
  return data;
}

/** Inline clickable citation pill (`[1]`, `[2]`) with hover preview & locator badge. */
export function MemoryCitationBadge({ citation, onSelect }) {
  const [hovered, setHovered] = useState(false);
  if (!citation) return null;
  const loc = citation.locator;
  const locLabel = loc?.type === 'pdf' ? `p.${loc.page}` : loc?.type === 'markdown' ? `L${loc.line}` : '';
  return html`<span
    style=${{ position: 'relative', display: 'inline-block', margin: '0 2px' }}
    onMouseEnter=${() => setHovered(true)}
    onMouseLeave=${() => setHovered(false)}
  >
    <button
      type="button"
      style=${badgeStyle}
      onClick=${() => onSelect?.(citation)}
      title=${`${citation.title || citation.source_id}${locLabel ? ` (${locLabel})` : ''}`}
    >
      [${citation.index}]${locLabel ? ` ${locLabel}` : ''}${citation.verified ? ' ✓' : ''}
    </button>
    ${hovered &&
    html`<div
      style=${{
        position: 'absolute',
        zIndex: 40,
        bottom: '125%',
        left: 0,
        width: '280px',
        padding: '10px',
        borderRadius: '10px',
        background: 'var(--osm-surface, #111827)',
        color: 'var(--osm-fg, #f9fafb)',
        border: '1px solid var(--osm-border, rgba(128,128,128,0.3))',
        boxShadow: '0 10px 25px rgba(0,0,0,0.25)',
        fontSize: '12px',
        lineHeight: 1.45,
      }}
    >
      <div style=${{ fontWeight: 700, marginBottom: '4px' }}>
        ${citation.title || citation.source_id}
      </div>
      <div style=${{ opacity: 0.85 }}>${(citation.excerpt || '').slice(0, 180)}</div>
    </div>`}
  </span>`;
}

/** Collapsible drawer listing verified citations & jump-to-source buttons. */
export function MemoryReferencesDrawer({ citations = [], open = true, onSelectCitation, onClose }) {
  if (!open) return null;
  return html`<div class="osm-root" style=${boxStyle}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: '10px' }}>
      <strong style=${{ fontSize: '14px' }}>Verified References (${citations.length})</strong>
      ${onClose && html`<button type="button" style=${ghostBtnStyle} onClick=${onClose}>Close</button>`}
    </div>
    ${citations.length === 0
      ? html`<div style=${subtleStyle}>No citations for this turn yet.</div>`
      : html`<div style=${{ display: 'grid', gap: '8px' }}>
          ${citations.map(
            (c) => html`<div
              key=${`${c.source_id}-${c.index}`}
              style=${{
                padding: '10px',
                borderRadius: '8px',
                border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
                cursor: 'pointer',
              }}
              onClick=${() => onSelectCitation?.(c)}
            >
              <div style=${{ display: 'flex', justifyContent: 'space-between', gap: '8px', marginBottom: '4px' }}>
                <span style=${{ fontWeight: 600, fontSize: '13px' }}>
                  [${c.index}] ${c.title || c.source_id}
                </span>
                <span style=${subtleStyle}>
                  rev ${c.content_revision ?? 1} · ${c.verified ? 'verified' : 'unverified'}
                </span>
              </div>
              <div style=${{ fontSize: '12px', opacity: 0.85 }}>${c.excerpt}</div>
            </div>`,
          )}
        </div>`}
  </div>`;
}

/** Lightweight PDF page & bounding-box citation jump viewer. */
export function MemoryPdfViewer({ title = 'Document', page = 1, bbox = null, excerpt = '', url = '' }) {
  return html`<div class="osm-root" style=${boxStyle}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: '10px' }}>
      <strong style=${{ fontSize: '14px' }}>${title}</strong>
      <span style=${badgeStyle}>Page ${page}</span>
    </div>
    ${url
      ? html`<iframe
          src=${`${url}#page=${page}`}
          title=${title}
          style=${{ width: '100%', height: '320px', border: 'none', borderRadius: '8px' }}
        />`
      : html`<div
          style=${{
            padding: '14px',
            borderRadius: '8px',
            background: 'var(--osm-bg, rgba(128,128,128,0.06))',
            fontSize: '13px',
            lineHeight: 1.55,
          }}
        >
          <div style=${{ ...subtleStyle, marginBottom: '6px' }}>
            Locator: page ${page}${bbox ? ` · bbox [${bbox.map((n) => Number(n).toFixed(2)).join(', ')}]` : ''}
          </div>
          <div>${excerpt || 'Select a PDF citation to jump directly to its highlighted span.'}</div>
        </div>`}
  </div>`;
}

/** Inline memory recall / forget confirmation step shown inside grounded chat turns. */
export function MemoryRecallStep({ stage = 'recall', evidenceCount = 0, items = [], onForget }) {
  const [expanded, setExpanded] = useState(false);
  return html`<div
    class="osm-root"
    style=${{
      padding: '8px 12px',
      borderRadius: '10px',
      border: '1px solid var(--osm-border, rgba(128,128,128,0.22))',
      fontSize: '12px',
      marginBottom: '8px',
    }}
  >
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
      <span>
        Memory step: <strong>${stage}</strong> · ${evidenceCount || items.length} grounded items
      </span>
      <button type="button" style=${ghostBtnStyle} onClick=${() => setExpanded(!expanded)}>
        ${expanded ? 'Hide' : 'Inspect'}
      </button>
    </div>
    ${expanded &&
    items.length > 0 &&
    html`<ul style=${{ margin: '8px 0 0', paddingLeft: '18px', display: 'grid', gap: '4px' }}>
      ${items.map(
        (it) => html`<li key=${it.id || it.source_id} style=${{ display: 'flex', justifyContent: 'space-between', gap: '8px' }}>
          <span>${it.title || it.subject || it.source_id}</span>
          ${onForget &&
          html`<button type="button" style=${ghostBtnStyle} onClick=${() => onForget(it.id || it.source_id)}>
            Forget
          </button>`}
        </li>`,
      )}
    </ul>`}
  </div>`;
}

function ChatInner({ baseUrl = '', token = '', space: propSpace, placeholder = 'Ask across your knowledge & memory…', onSelectCitation }) {
  const ctxSpace = useMemory((s) => s.space);
  const activeSpace = propSpace || ctxSpace || 'personal';
  const [query, setQuery] = useState('');
  const [messages, setMessages] = useState([]);
  const [loading, setLoading] = useState(false);
  const [activeCit, setActiveCit] = useState(null);

  async function send(e) {
    e?.preventDefault();
    const q = query.trim();
    if (!q || loading) return;
    setQuery('');
    setLoading(true);
    setMessages((prev) => [...prev, { role: 'user', content: q }]);
    try {
      const data = await apiFetch(baseUrl, token, '/v1/chat/completions', {
        method: 'POST',
        body: JSON.stringify({
          model: `space:${activeSpace}`,
          messages: [{ role: 'user', content: q }],
        }),
      });
      const content = data?.choices?.[0]?.message?.content || 'No response.';
      const citations = data?.opensecond_citations || [];
      const followUps = data?.opensecond_follow_ups || [];
      setMessages((prev) => [...prev, { role: 'assistant', content, citations, followUps }]);
    } catch (err) {
      setMessages((prev) => [...prev, { role: 'assistant', content: `Error: ${err.message}`, citations: [] }]);
    } finally {
      setLoading(false);
    }
  }

  return html`<div style=${{ ...boxStyle, display: 'grid', gap: '12px' }}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
      <strong style=${{ fontSize: '15px' }}>Grounded Memory Chat</strong>
      <span style=${badgeStyle}>space:${activeSpace}</span>
    </div>
    <div style=${{ display: 'grid', gap: '10px', maxHeight: '340px', overflowY: 'auto' }}>
      ${messages.length === 0 &&
      html`<div style=${subtleStyle}>Ask a question to synthesize grounded findings with verbatim-verified citations.</div>`}
      ${messages.map(
        (m, idx) => html`<div
          key=${idx}
          style=${{
            padding: '10px 12px',
            borderRadius: '10px',
            background: m.role === 'user' ? 'var(--osm-accent-soft, rgba(59,130,246,0.1))' : 'var(--osm-bg, rgba(128,128,128,0.06))',
            fontSize: '13px',
            whiteSpace: 'pre-wrap',
          }}
        >
          ${m.role === 'assistant' &&
          m.citations?.length > 0 &&
          html`<${MemoryRecallStep} stage="verified_citations" evidenceCount=${m.citations.length} items=${m.citations} />`}
          <div>${m.content}</div>
          ${m.citations?.length > 0 &&
          html`<div style=${{ marginTop: '8px', display: 'flex', flexWrap: 'wrap', gap: '4px' }}>
            ${m.citations.map(
              (c) => html`<${MemoryCitationBadge}
                key=${c.index}
                citation=${c}
                onSelect=${(cit) => {
                  setActiveCit(cit);
                  onSelectCitation?.(cit);
                }}
              />`,
            )}
          </div>`}
        </div>`,
      )}
    </div>
    ${activeCit && html`<${MemoryReferencesDrawer} citations=${[activeCit]} open=${true} onClose=${() => setActiveCit(null)} />`}
    <form onSubmit=${send} style=${{ display: 'flex', gap: '8px' }}>
      <input
        style=${inputStyle}
        value=${query}
        onInput=${(e) => setQuery(e.target.value)}
        placeholder=${placeholder}
      />
      <button type="submit" style=${btnStyle} disabled=${loading}>${loading ? 'Thinking…' : 'Ask'}</button>
    </form>
  </div>`;
}

/** Grounded RAG Chat widget with inline verified citations & follow-ups. */
export function MemoryChat(props) {
  return html`<${MaybeProvider} ...${props}><${ChatInner} ...${props} /><//>`;
}

/** Documents library & folder tree view. */
export function MemoryDocuments({ documents = [], onSelect, onUpload }) {
  const [filter, setFilter] = useState('');
  const shown = useMemo(
    () => documents.filter((d) => !filter || `${d.title} ${d.folder_path || ''}`.toLowerCase().includes(filter.toLowerCase())),
    [documents, filter],
  );
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: '8px' }}>
      <strong>Documents (${shown.length})</strong>
      ${onUpload && html`<button type="button" style=${btnStyle} onClick=${onUpload}>Upload</button>`}
    </div>
    <input style=${inputStyle} value=${filter} onInput=${(e) => setFilter(e.target.value)} placeholder="Filter documents or folders…" />
    ${shown.length === 0
      ? html`<div style=${subtleStyle}>No documents ingested yet.</div>`
      : html`<div style=${{ display: 'grid', gap: '6px' }}>
          ${shown.map(
            (d) => html`<div
              key=${d.id}
              onClick=${() => onSelect?.(d)}
              style=${{
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                padding: '8px 10px',
                borderRadius: '8px',
                border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
                cursor: 'pointer',
              }}
            >
              <div>
                <div style=${{ fontWeight: 600, fontSize: '13px' }}>${d.title}</div>
                <div style=${subtleStyle}>${d.folder_path || '/'} · attempt ${d.current_attempt ?? 1}</div>
              </div>
              <span style=${badgeStyle}>${d.parse_status || 'completed'}</span>
            </div>`,
          )}
        </div>`}
  </div>`;
}

/** Live multi-source ingestion queue & per-document processing progress timeline. */
export function MemoryIngestQueue({ jobs = [], onRetry }) {
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '8px' }}>
    <strong>Ingestion Queue (${jobs.length})</strong>
    ${jobs.length === 0
      ? html`<div style=${subtleStyle}>All ingestion pools are idle.</div>`
      : jobs.map(
          (j) => html`<div
            key=${j.id}
            style=${{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              padding: '8px 10px',
              borderRadius: '8px',
              border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
            }}
          >
            <div>
              <div style=${{ fontWeight: 600, fontSize: '13px' }}>${j.title || j.kind || j.id}</div>
              <div style=${subtleStyle}>pool: ${j.pool || 'ingest'} · ${j.state || 'queued'}</div>
            </div>
            ${j.state === 'failed' && onRetry && html`<button type="button" style=${ghostBtnStyle} onClick=${() => onRetry(j.id)}>Retry</button>`}
          </div>`,
        )}
  </div>`;
}

/** Visual Chunk Inspector with inline OCC editing & one-click revision revert. */
export function MemoryChunkInspector({ chunks = [], onEdit, onRevert }) {
  const [editingId, setEditingId] = useState(null);
  const [draft, setDraft] = useState('');
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <strong>Chunk Inspector (${chunks.length})</strong>
    ${chunks.map(
      (c) => html`<div
        key=${c.id}
        style=${{
          padding: '10px',
          borderRadius: '8px',
          border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
          display: 'grid',
          gap: '6px',
        }}
      >
        <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <span style=${{ fontSize: '12px', fontWeight: 600 }}>${c.context_header || c.id}</span>
          <span style=${subtleStyle}>${c.chunk_type || 'text'} · rev ${c.content_revision ?? 1}</span>
        </div>
        ${editingId === c.id
          ? html`<div style=${{ display: 'grid', gap: '6px' }}>
              <textarea style=${{ ...inputStyle, minHeight: '72px' }} value=${draft} onInput=${(e) => setDraft(e.target.value)} />
              <div style=${{ display: 'flex', gap: '6px' }}>
                <button
                  type="button"
                  style=${btnStyle}
                  onClick=${() => {
                    onEdit?.(c.id, c.content_revision ?? 1, draft);
                    setEditingId(null);
                  }}
                >
                  Save Revision
                </button>
                <button type="button" style=${ghostBtnStyle} onClick=${() => setEditingId(null)}>Cancel</button>
              </div>
            </div>`
          : html`<div style=${{ fontSize: '13px', whiteSpace: 'pre-wrap' }}>${c.content}</div>`}
        <div style=${{ display: 'flex', gap: '6px' }}>
          <button
            type="button"
            style=${ghostBtnStyle}
            onClick=${() => {
              setEditingId(c.id);
              setDraft(c.content);
            }}
          >
            Edit Inline
          </button>
          ${onRevert &&
          (c.content_revision ?? 1) > 1 &&
          html`<button type="button" style=${ghostBtnStyle} onClick=${() => onRevert(c.id, (c.content_revision ?? 2) - 1)}>
            Revert
          </button>`}
        </div>
      </div>`,
    )}
  </div>`;
}

/** Live Adaptive 3-Tier & Parent-Child Chunking Debugger calling `/api/v1/documents/parse-preview`. */
export function MemoryChunkDebugger({ baseUrl = '', token = '', space = 'personal' }) {
  const [text, setText] = useState('# Overview\n\nPaste Markdown or text here to preview adaptive chunking.');
  const [chunkSize, setChunkSize] = useState(384);
  const [report, setReport] = useState(null);
  const [err, setErr] = useState('');

  async function runPreview() {
    setErr('');
    try {
      const data = await apiFetch(baseUrl, token, '/api/v1/documents/parse-preview', {
        method: 'POST',
        body: JSON.stringify({
          filename: 'preview.md',
          space,
          text,
          chunking_policy: {
            child_chunk_chars: Number(chunkSize) || 384,
            child_overlap_chars: 48,
            parent_chunk_chars: 2048,
            enable_parent_child: true,
            protect_atomic_spans: true,
          },
        }),
      });
      setReport(data.chunking);
    } catch (e) {
      setErr(e.message);
    }
  }

  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <strong>Live Chunking Debugger</strong>
    <textarea style=${{ ...inputStyle, minHeight: '90px' }} value=${text} onInput=${(e) => setText(e.target.value)} />
    <div style=${{ display: 'flex', gap: '8px', alignItems: 'center' }}>
      <label style=${subtleStyle}>Child chars:</label>
      <input type="number" style=${{ ...inputStyle, width: '100px' }} value=${chunkSize} onInput=${(e) => setChunkSize(e.target.value)} />
      <button type="button" style=${btnStyle} onClick=${runPreview}>Preview Chunks</button>
    </div>
    ${err && html`<div style=${{ color: '#ef4444', fontSize: '12px' }}>${err}</div>`}
    ${report &&
    html`<div style=${{ display: 'grid', gap: '6px' }}>
      <div style=${subtleStyle}>
        Tier: <strong>${report.profile?.selected_tier}</strong> · ${report.parent_count} parents · ${report.child_count} indexed children
      </div>
      <${MemoryChunkInspector} chunks=${report.chunks || []} />
    </div>`}
  </div>`;
}

/** Multimodal Image Evidence Gallery (captions, OCR text, and chart flags). */
export function MemoryImageGallery({ images = [], onSelect }) {
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <strong>Image Evidence Gallery (${images.length})</strong>
    ${images.length === 0
      ? html`<div style=${subtleStyle}>No extracted image evidence chunks yet.</div>`
      : html`<div style=${{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(200px, 1fr))', gap: '10px' }}>
          ${images.map(
            (img) => html`<div
              key=${img.id}
              onClick=${() => onSelect?.(img)}
              style=${{
                padding: '10px',
                borderRadius: '8px',
                border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
                cursor: 'pointer',
              }}
            >
              <div style=${{ fontWeight: 600, fontSize: '12px', marginBottom: '4px' }}>${img.context_header || img.id}</div>
              <div style=${{ fontSize: '12px', opacity: 0.85 }}>${img.content}</div>
            </div>`,
          )}
        </div>`}
  </div>`;
}

/** Curated FAQ / Q&A Manager with live negative-question-aware retrieval test. */
export function MemoryFaqManager({ baseUrl = '', token = '', space = 'personal' }) {
  const [entries, setEntries] = useState([]);
  const [testQuery, setTestQuery] = useState('');
  const [hits, setHits] = useState(null);

  useEffect(() => {
    if (!baseUrl) return;
    apiFetch(baseUrl, token, `/api/v1/faq?space=${encodeURIComponent(space)}`)
      .then((d) => setEntries(d.entries || []))
      .catch(() => {});
  }, [baseUrl, token, space]);

  async function runSearch(e) {
    e?.preventDefault();
    if (!testQuery.trim()) return;
    try {
      const d = await apiFetch(baseUrl, token, '/api/v1/faq/search', {
        method: 'POST',
        body: JSON.stringify({ space, query: testQuery, limit: 5 }),
      });
      setHits(d.hits || []);
    } catch {
      setHits([]);
    }
  }

  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <strong>Curated FAQ Manager (${entries.length})</strong>
    <form onSubmit=${runSearch} style=${{ display: 'flex', gap: '8px' }}>
      <input style=${inputStyle} value=${testQuery} onInput=${(e) => setTestQuery(e.target.value)} placeholder="Test FAQ retrieval & negative-question filter…" />
      <button type="submit" style=${btnStyle}>Test</button>
    </form>
    ${hits !== null &&
    html`<div style=${subtleStyle}>Matched ${hits.length} FAQ entries${hits[0]?.exact_match ? ' (exact fast-path)' : ''}.</div>`}
    ${entries.map(
      (e) => html`<div key=${e.id} style=${{ padding: '8px', borderRadius: '8px', border: '1px solid var(--osm-border, rgba(128,128,128,0.2))' }}>
        <div style=${{ fontWeight: 600, fontSize: '13px' }}>${e.standard_question}</div>
        <div style=${{ fontSize: '12px', opacity: 0.85, marginTop: '4px' }}>${e.answer}</div>
      </div>`,
    )}
  </div>`;
}

/** Cognitive Living Wiki Browser with backlinks, Hub Mode badge, and AGM conflict lint issues. */
export function MemoryWikiBrowser({ baseUrl = '', token = '', space = 'personal' }) {
  const [pages, setPages] = useState([]);
  const [issues, setIssues] = useState([]);
  const [selected, setSelected] = useState(null);

  useEffect(() => {
    if (!baseUrl) return;
    apiFetch(baseUrl, token, `/api/v1/wiki/pages?space=${encodeURIComponent(space)}`)
      .then((d) => {
        setPages(d.pages || []);
        if (d.pages?.length && !selected) setSelected(d.pages[0]);
      })
      .catch(() => {});
    apiFetch(baseUrl, token, `/api/v1/wiki/lint?space=${encodeURIComponent(space)}`)
      .then((d) => setIssues(d.issues || []))
      .catch(() => {});
  }, [baseUrl, token, space]);

  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
      <strong>Living Wiki (${pages.length} pages)</strong>
      <span style=${badgeStyle}>${issues.length} lint findings</span>
    </div>
    <div style=${{ display: 'grid', gridTemplateColumns: '180px 1fr', gap: '12px' }}>
      <div style=${{ display: 'grid', gap: '4px', alignContent: 'start' }}>
        ${pages.map(
          (p) => html`<button
            key=${p.id}
            type="button"
            style=${{ ...ghostBtnStyle, textAlign: 'left', fontWeight: selected?.id === p.id ? 700 : 400 }}
            onClick=${() => setSelected(p)}
          >
            ${p.title}${p.is_hub ? ' ★' : ''}
          </button>`,
        )}
      </div>
      <div style=${{ fontSize: '13px', whiteSpace: 'pre-wrap' }}>
        ${selected ? selected.content : 'Select a wiki page to inspect synthesized content and backlinks.'}
      </div>
    </div>
  </div>`;
}

/** Enterprise DataSource Connector Catalog & Binding List. */
export function MemoryConnectorList({ baseUrl = '', token = '', connectors: initialConnectors = null, onSelect }) {
  const [connectors, setConnectors] = useState(initialConnectors || []);
  useEffect(() => {
    if (initialConnectors || !baseUrl) return;
    apiFetch(baseUrl, token, '/api/v1/connectors/catalog')
      .then((d) => setConnectors(d.connectors || []))
      .catch(() => {});
  }, [baseUrl, token, initialConnectors]);

  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <strong>Enterprise Connectors (${connectors.length})</strong>
    <div style=${{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(175px, 1fr))', gap: '8px' }}>
      ${connectors.map(
        (c) => html`<div
          key=${c.provider}
          onClick=${() => onSelect?.(c)}
          style=${{
            padding: '10px',
            borderRadius: '8px',
            border: '1px solid var(--osm-border, rgba(128,128,128,0.2))',
            cursor: 'pointer',
          }}
        >
          <div style=${{ fontWeight: 600, fontSize: '13px' }}>${c.display_name}</div>
          <div style=${subtleStyle}>${c.auth_flow} · ${c.supports_incremental ? 'incremental' : 'full'}</div>
        </div>`,
      )}
    </div>
  </div>`;
}

/** Connector Sync Logs & Error Samples Drawer. */
export function MemorySyncLogsDrawer({ logs = [], open = true, onClose }) {
  if (!open) return null;
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '8px' }}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
      <strong>Sync Logs (${logs.length})</strong>
      ${onClose && html`<button type="button" style=${ghostBtnStyle} onClick=${onClose}>Close</button>`}
    </div>
    ${logs.length === 0
      ? html`<div style=${subtleStyle}>No connector sync runs recorded yet.</div>`
      : logs.map(
          (l) => html`<div key=${l.id} style=${{ padding: '8px', borderRadius: '8px', border: '1px solid var(--osm-border, rgba(128,128,128,0.2))' }}>
            <div style=${{ fontWeight: 600, fontSize: '12px' }}>${l.datasource_id} — ${l.status}</div>
            <div style=${subtleStyle}>+${l.upserted} upserted · ${l.skipped} skipped · ${l.forgotten} forgotten · ${l.failed} failed</div>
          </div>`,
        )}
  </div>`;
}

/** Embeddable Channel & Floating Launcher Snippet Configurator. */
export function MemoryEmbedConfigurator({ baseUrl = 'https://memory.example.com', channel = 'support-docs', space = 'docs' }) {
  const snippet = `<script type="module" src="${baseUrl}/launcher.js" data-base-url="${baseUrl}" data-channel="${channel}" data-space="${space}" data-token-endpoint="/api/v1/embed/${channel}/exchange"></script>`;
  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '8px' }}>
    <strong>Embed Launcher Snippet</strong>
    <div style=${subtleStyle}>Drop this tag into any web app to mount the floating grounded memory assistant with automatic 80% TTL token refresh.</div>
    <pre
      style=${{
        margin: 0,
        padding: '10px',
        borderRadius: '8px',
        background: 'var(--osm-bg, rgba(128,128,128,0.08))',
        overflowX: 'auto',
        fontSize: '12px',
      }}
    ><code>${snippet}</code></pre>
  </div>`;
}

/** Visual Evaluation & Security/Unlearning Compliance Scorecard Panel. */
export function MemoryEvalPanel({ baseUrl = '', token = '', space = '', runs: initialRuns = null }) {
  const [runs, setRuns] = useState(initialRuns || []);
  useEffect(() => {
    if (initialRuns || !baseUrl) return;
    const qs = space ? `?space=${encodeURIComponent(space)}` : '';
    apiFetch(baseUrl, token, `/api/v1/evaluations${qs}`)
      .then((d) => setRuns(d.runs || []))
      .catch(() => {});
  }, [baseUrl, token, space, initialRuns]);

  return html`<div class="osm-root" style=${{ ...boxStyle, display: 'grid', gap: '10px' }}>
    <div style=${{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
      <strong>Evaluation &amp; Compliance Scorecards (${runs.length})</strong>
      <span style=${badgeStyle}>Recall@K · MRR · NDCG · Security</span>
    </div>
    ${runs.length === 0
      ? html`<div style=${subtleStyle}>No evaluation runs recorded yet. POST /api/v1/evaluations to score a Space.</div>`
      : html`<div style=${{ display: 'grid', gap: '8px' }}>
          ${runs.map(
            (r) => html`<div key=${r.id} style=${{ padding: '10px', borderRadius: '8px', border: '1px solid var(--osm-border, rgba(128,128,128,0.2))' }}>
              <div style=${{ display: 'flex', justifyContent: 'space-between', gap: '8px', marginBottom: '4px' }}>
                <strong style=${{ fontSize: '13px' }}>${r.suite_name} (${r.space})</strong>
                <span style=${badgeStyle}>${r.security_passed ? 'Security PASS' : 'Security FAIL'}</span>
              </div>
              <div style=${subtleStyle}>
                Recall@${r.top_k}: ${(Number(r.recall_at_k) * 100).toFixed(1)}% · MRR: ${(Number(r.mrr) * 100).toFixed(1)}% · NDCG: ${(Number(r.ndcg_at_k) * 100).toFixed(1)}% · Security: ${(Number(r.security_score) * 100).toFixed(1)}%
              </div>
            </div>`,
          )}
        </div>`}
  </div>`;
}
