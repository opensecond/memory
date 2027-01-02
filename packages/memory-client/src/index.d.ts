export class ApiError extends Error {
  readonly status: number;
  readonly offline: boolean;
  readonly locked: boolean;
  constructor(message: string, status: number);
}

export interface MemoryTransportRequestOptions {
  method?: 'GET' | 'POST' | 'DELETE';
  body?: unknown;
  signal?: AbortSignal;
}

/**
 * Pluggable transport interface allowing host applications to connect directly to an
 * `opensecond-memory` server OR proxy calls through their own authenticated BFF / IPC layer.
 */
export interface MemoryTransport {
  readonly baseUrl?: string;
  request<T = unknown>(path: string, options?: MemoryTransportRequestOptions): Promise<T>;
  setToken?(value: string): void;
}

export interface HttpTransportOptions {
  /** Base URL of the `opensecond-memory` server (e.g. `http://127.0.0.1:8742`). Empty string uses same-origin. */
  baseUrl?: string;
  /** Static Bearer token. */
  token?: string;
  /** Dynamic Bearer token resolver called per request. */
  getToken?: () => string | null | undefined | Promise<string | null | undefined>;
  /** Extra HTTP headers attached to every request. */
  headers?: Record<string, string> | (() => Record<string, string> | Promise<Record<string, string>>);
  /** Fetch credentials policy (`include`, `same-origin`, `omit`). */
  credentials?: RequestCredentials;
  /** Custom `fetch` implementation. */
  fetch?: typeof fetch;
  /** Optional `sessionStorage` key for persisting a manually entered token. */
  tokenStorageKey?: string | null;
}

export interface HealthInfo {
  status: string;
  service: string;
  version: string;
  readonly: boolean;
  memory_enabled?: boolean;
  allowed_spaces: string[] | null;
  write_space: string;
  multi_space_read: boolean;
  embeddings_enabled: boolean;
  reranker_enabled: boolean;
  extractor_enabled: boolean;
  memory_model_enabled?: boolean;
}

export interface SpaceSummary {
  space: string;
  active_facts: number;
  concepts: number;
  edges: number;
  standing_lessons: number;
  trial_lessons: number;
  open_conflicts: number;
  health_due: number;
}

export interface MemoryFact {
  id: string;
  space: string;
  subject: string;
  attribute: string;
  value: string;
  title: string;
  category: string;
  authority: string;
  source: string;
  evidence: string | null;
  status: 'active' | 'superseded' | 'contested' | 'retracted';
  pinned: boolean;
  tags: string[];
  entity_id: string;
  slot_key: string;
  claim_id: string;
  valid_from: number;
  valid_until: number | null;
  created_at: number;
  updated_at: number;
  last_recalled_at: number | null;
  superseded_by: string | null;
  retrievability?: number | null;
  health?: string;
}

export interface EnrichedMemory extends MemoryFact {
  rawTitle: string;
  body: string;
  text: string;
  label: string;
  shelf: string | null;
  shelfKey: string | null;
  statement: boolean;
  strength: number | null;
}

export interface RecallHit {
  fact: MemoryFact;
  score: number;
  lexical_score: number;
  graph_activation: number;
  embedding_score: number | null;
  retrievability: number | null;
  health: string;
}

export interface RecallResponse {
  hits: RecallHit[];
  elapsed_ms: number;
  used_embeddings: boolean;
  reranked: boolean;
  abstained: boolean;
  abstained_reason?: string | null;
}

export type ModuleMode = 'active' | 'shadow' | 'off';

export interface PluginDescriptor {
  id: string;
  description: string;
  mode: ModuleMode;
}

export interface PipelineManifest {
  ingest_stages: PluginDescriptor[];
  primary_retrievers: PluginDescriptor[];
  expansion_retrievers: PluginDescriptor[];
  fusion: PluginDescriptor;
  reranker: PluginDescriptor;
  abstention_gate: PluginDescriptor;
}

export type ModelHealthStatus = 'ready' | 'loading' | 'unreachable' | 'downloaded' | 'missing';

export interface ModelHealthItem {
  id: 'embeddings' | 'reranker' | 'memory_model' | 'extractor' | string;
  label: string;
  role: string;
  required: boolean;
  status: ModelHealthStatus;
  configured: boolean;
  downloaded: boolean;
  configured_model: string | null;
  recommended_model: string;
  filename: string;
  size_label: string;
  endpoint: string | null;
  latency_ms: number | null;
  download_url: string;
  repo_url: string;
  install_command: string;
  run_command: string;
  cli_flag: string;
  detail: string;
}

export interface ModelsHealthReport {
  checked_at: number;
  all_ready: boolean;
  ready_count: number;
  required_count: number;
  models_dir: string;
  install_all_command: string;
  update_command: string;
  models: ModelHealthItem[];
}

export interface MemoryClient {
  readonly transport: MemoryTransport;
  request<T = unknown>(path: string, body?: unknown, opts?: { signal?: AbortSignal }): Promise<T>;
  setToken(value: string): void;
  health(opts?: { signal?: AbortSignal }): Promise<HealthInfo>;
  pulse(opts?: { signal?: AbortSignal }): Promise<{ stamp: string; used: Array<{ id: string; at: number }>; memory_enabled?: boolean }>;
  overview(space?: string, opts?: { signal?: AbortSignal }): Promise<{
    health: HealthInfo;
    auth_required: boolean;
    spaces: SpaceSummary[];
    attention: { conflicts: unknown[]; fading: unknown[]; trials: unknown[] };
  }>;
  spaces(opts?: { signal?: AbortSignal }): Promise<{ spaces: SpaceSummary[] }>;
  map(space?: string, opts?: { signal?: AbortSignal }): Promise<{
    ideas: unknown[];
    links: unknown[];
    near: unknown[];
    basis: Record<string, unknown>;
  }>;
  graph(space?: string, opts?: { signal?: AbortSignal }): Promise<{ nodes: unknown[]; edges: unknown[] }>;
  facts(params?: { space?: string; status?: string; limit?: number }, opts?: { signal?: AbortSignal }): Promise<{ facts: MemoryFact[] }>;
  remember(payload: Record<string, unknown>, opts?: { signal?: AbortSignal }): Promise<{ fact: MemoryFact }>;
  factTrail(params: { space: string; fact_id: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  reviseFact(payload: { space: string; fact_id: string; value: string }, opts?: { signal?: AbortSignal }): Promise<{ fact: MemoryFact }>;
  pinFact(payload: { space: string; fact_id: string; pinned: boolean }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  forgetFact(payload: { space: string; fact_id: string; reason?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  review(payload: { space: string; item_id: string; outcome: string }, opts?: { signal?: AbortSignal }): Promise<{ next_interval_days: number }>;
  recall(payload: { query: string; space?: string; active_space?: string; limit?: number; include_superseded?: boolean; reinforce?: boolean }, opts?: { signal?: AbortSignal }): Promise<RecallResponse>;
  ingest(payload: { space?: string; text: string; dry_run?: boolean }, opts?: { signal?: AbortSignal }): Promise<Record<string, unknown>>;
  link(payload: { space: string; from: string; to: string; kind: string; weight?: number; rationale?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  unlink(payload: { space: string; from: string; to: string; kind: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  lessons(space?: string, opts?: { signal?: AbortSignal }): Promise<{ lessons: unknown[] }>;
  addLesson(payload: { space?: string; rule: string; standing?: boolean; trigger_signature?: string; environment_tags?: string[]; verified_steps?: string[]; anti_patterns?: string[]; source_fact_id?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  promoteLesson(payload: { space: string; lesson_id: number; rule?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  dropLesson(payload: { space: string; lesson_id: number }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  lessonFeedback(payload: { space?: string; lesson_id: number; outcome: 'success' | 'failure'; note?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  matchPlaybooks(payload: { space?: string; spaces?: string[]; query: string; environment_tags?: string[]; limit?: number }, opts?: { signal?: AbortSignal }): Promise<{ matches: unknown[] }>;
  forgetLesson(payload: { space?: string; lesson_id: number }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  feedback(payload: { space?: string; fact_ids: string[]; outcome: 'helpful' | 'unused' | 'wrong' | 'outdated'; reason?: string; replacement_value?: string; query?: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  feedbackStats(space?: string, opts?: { signal?: AbortSignal }): Promise<{ helpful_count: number; unused_count: number; wrong_count: number; outdated_count: number; total_feedback: number; hit_rate: number; utility_ratio: number; last_feedback_at?: number }>;
  conflicts(space?: string, opts?: { signal?: AbortSignal }): Promise<{ conflicts: unknown[] }>;
  resolveConflict(payload: { space: string; conflict_id: string; claim_id: string }, opts?: { signal?: AbortSignal }): Promise<unknown>;
  history(params?: { space?: string; limit?: number }, opts?: { signal?: AbortSignal }): Promise<{ entries: unknown[] }>;
  modules(opts?: { signal?: AbortSignal }): Promise<{ health: HealthInfo; manifest: PipelineManifest }>;
  setModuleMode(payload: { module_id: string; mode: ModuleMode }, opts?: { signal?: AbortSignal }): Promise<{ manifest: PipelineManifest }>;
  modelsHealth(opts?: { signal?: AbortSignal }): Promise<ModelsHealthReport>;
  rollups(space?: string, opts?: { signal?: AbortSignal }): Promise<Record<string, unknown>>;
  consolidate(payload: { space?: string; dry_run?: boolean }, opts?: { signal?: AbortSignal }): Promise<{ living_rollups: number }>;
  /** `command` is there when the server only lasts as long as its UI is open: give it to apps instead of `mcp_url`. */
  setup(opts?: { signal?: AbortSignal }): Promise<{ mcp_url: string; command?: string; clients: Array<{ id: string; label: string; hint: string; snippet: string }> }>;
  getSwitch(opts?: { signal?: AbortSignal }): Promise<{ enabled: boolean }>;
  setSwitch(enabled: boolean, opts?: { signal?: AbortSignal }): Promise<{ enabled: boolean }>;
}

export interface MemoryRoute {
  page: 'start' | 'memories' | 'rules' | 'digests' | 'map' | 'connect' | 'engine' | 'history';
  open: string | null;
}

export interface MemoryStoreOptions {
  initialSpace?: string | null;
  lockedSpace?: string | null;
  initialPage?: MemoryRoute['page'];
  routing?: 'memory' | 'hash' | 'controlled';
  pollIntervalMs?: number;
  persist?: boolean;
  storagePrefix?: string;
  readonly?: boolean;
  onSelectMemory?: (id: string | null) => void;
  onSpaceChange?: (space: string | null) => void;
  onNavigate?: (route: MemoryRoute) => void;
  onUnauthorized?: () => void;
  onToast?: (toast: { id: number; text: string; quote: string | null; tone: string }) => void;
}

export interface MemoryStoreState {
  phase: 'loading' | 'ready' | 'locked' | 'offline';
  health: HealthInfo | null;
  modelsHealth: ModelsHealthReport | null;
  auth: boolean;
  readonlyOverride: boolean;
  lockedSpace: string | null;
  spaces: SpaceSummary[];
  conflicts: unknown[];
  lessons: unknown[];
  memories: EnrichedMemory[];
  byId: Map<string, EnrichedMemory>;
  ideas: Map<string, unknown>;
  links: unknown[];
  near: unknown[];
  basis: Record<string, unknown>;
  hues: Record<string, number>;
  scene: unknown;
  fresh: Set<string>;
  used: { ids: string[]; at: number } | null;
  space: string | null;
  ask: string;
  route: MemoryRoute;
  palette: { text: string } | null;
  composer: Record<string, unknown> | null;
  later: Set<string>;
  toasts: Array<{ id: number; text: string; quote: string | null; action: string | null; run: (() => void) | null; tone: string }>;
  theme: number;
}

export interface MemoryStore {
  readonly client: MemoryClient;
  readonly routing: 'memory' | 'hash' | 'controlled';
  get(): MemoryStoreState;
  set(patch: Partial<MemoryStoreState> | ((state: MemoryStoreState) => Partial<MemoryStoreState>)): void;
  subscribe(listener: () => void): () => void;
  load(): Promise<void>;
  start(): void;
  dispose(): void;
  bumpTheme(): void;
  go(page: MemoryRoute['page'], open?: string | null): void;
  linkTo(page: MemoryRoute['page']): string;
  openMemory(id: string): void;
  closeMemory(): void;
  ask(text: string): void;
  toast(msg: { text: string; quote?: string | null; action?: string | null; run?: (() => void) | null; tone?: string; time?: number }): void;
  dismiss(id: number): void;
  named(name: string): EnrichedMemory | null;
  claim(id: string): void;
  placeOf(id: string): [number, number] | undefined;
  inherit(oldId: string, newId: string, place?: [number, number]): void;
  readonly actions: Record<string, (...args: unknown[]) => Promise<unknown>>;
}

export function createHttpTransport(options?: HttpTransportOptions): MemoryTransport;
export function createMemoryClient(transportOrOptions?: MemoryTransport | HttpTransportOptions): MemoryClient;
export function createMemoryStore(client: MemoryClient, options?: MemoryStoreOptions): MemoryStore;

export const KINDS: ReadonlyArray<{ id: string; out: string; back: string }>;
export function kindOf(id: string): { id: string; out: string; back: string };
export function count(n: number, word: string): string;
export function shownMemories(state: MemoryStoreState): EnrichedMemory[];
export function shownLessons(state: MemoryStoreState): unknown[];
export function canWrite(state: MemoryStoreState): boolean;
export function isMemoryEnabled(state: MemoryStoreState): boolean;
export function homeSpace(state: MemoryStoreState): string;
export function questions(state: MemoryStoreState): unknown[];
export function shallowEqual(a: unknown, b: unknown): boolean;
