import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveAdminSections, renderAdminSummaryHtml } from '../src/index.js';

test('Lite capabilities hide enterprise-only admin sections cleanly', () => {
  const sections = resolveAdminSections({ enterprise: false, features: {} });
  const enabled = sections.filter((s) => s.enabled).map((s) => s.id);
  assert.deepEqual(enabled, ['evaluations']);
});

test('Enterprise capabilities unlock full admin console sections', () => {
  const caps = {
    enterprise: true,
    features: {
      rebac: true,
      scoped_api_keys: true,
      model_governance: true,
      durable_jobs: true,
      evaluations: true,
      audit_log: true,
    },
  };
  const sections = resolveAdminSections(caps);
  assert.equal(sections.filter((s) => s.enabled).length, 6);
  const html = renderAdminSummaryHtml(caps);
  assert.ok(html.includes('Organizations & ReBAC'));
  assert.ok(html.includes('Signed Audit Log'));
});
