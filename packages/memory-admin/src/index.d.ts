export interface AdminSection {
  id: string;
  label: string;
  enabled: boolean;
}

export function resolveAdminSections(capabilities?: Record<string, unknown> | null): AdminSection[];
export function probeCapabilities(baseUrl?: string, token?: string): Promise<Record<string, unknown>>;
export function renderAdminSummaryHtml(capabilities?: Record<string, unknown> | null): string;
