// @opensecond/memory-admin
// Capability-gated Enterprise Admin Console primitives.
// In Lite/single-user mode (`capabilities.enterprise === false`), admin panels hide gracefully
// while keeping the standalone Studio fast and clutter-free.

/**
 * Computes which Enterprise Admin Console tabs should be visible for a deployment's
 * `GET /api/v1/capabilities` payload.
 *
 * @param {object|null|undefined} capabilities
 * @returns {Array<{ id: string, label: string, enabled: boolean }>}
 */
export function resolveAdminSections(capabilities) {
  const enterprise = Boolean(capabilities?.enterprise);
  const f = capabilities?.features ?? {};
  return [
    { id: 'orgs_rebac', label: 'Organizations & ReBAC', enabled: enterprise && Boolean(f.rebac ?? true) },
    { id: 'api_keys', label: 'Scoped API Keys', enabled: enterprise && Boolean(f.scoped_api_keys ?? true) },
    { id: 'models_finops', label: 'Models & FinOps', enabled: enterprise && Boolean(f.model_governance ?? true) },
    { id: 'jobs_runtime', label: 'Durable Jobs & Workers', enabled: enterprise && Boolean(f.durable_jobs ?? true) },
    { id: 'evaluations', label: 'Evaluations & Compliance', enabled: Boolean(f.evaluations ?? true) },
    { id: 'audit_log', label: 'Signed Audit Log', enabled: enterprise && Boolean(f.audit_log ?? true) },
  ];
}

/**
 * Fetches `/api/v1/capabilities` from an OpenSecond Memory server.
 *
 * @param {string} baseUrl
 * @param {string} [token]
 */
export async function probeCapabilities(baseUrl = '', token = '') {
  const headers = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  const res = await fetch(`${baseUrl.replace(/\/$/, '')}/api/v1/capabilities`, { headers });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return res.json();
}

/**
 * Renders a lightweight HTML summary card for an admin console host shell (framework-agnostic).
 *
 * @param {object} capabilities
 * @returns {string}
 */
export function renderAdminSummaryHtml(capabilities) {
  const sections = resolveAdminSections(capabilities).filter((s) => s.enabled);
  const mode = capabilities?.enterprise ? 'Enterprise' : 'Lite';
  const items = sections.map((s) => `<li data-admin-section="${s.id}">${s.label}</li>`).join('');
  return `<section class="osm-root osm-admin" data-mode="${mode.toLowerCase()}"><h2>OpenSecond Memory (${mode})</h2><ul>${items}</ul></section>`;
}
