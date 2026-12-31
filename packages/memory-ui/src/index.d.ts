import type {
  EnrichedMemory,
  MemoryClient,
  MemoryRoute,
  MemoryStore,
  MemoryStoreState,
} from '@opensecond/memory-client';

export type ThemeMode = 'auto' | 'light' | 'dark';

export interface MemoryProviderProps {
  store?: MemoryStore | null;
  client?: MemoryClient | null;
  baseUrl?: string;
  token?: string;
  getToken?: () => string | null | undefined | Promise<string | null | undefined>;
  headers?: Record<string, string> | (() => Record<string, string> | Promise<Record<string, string>>);
  space?: string | null;
  initialSpace?: string | null;
  lockedSpace?: string | null;
  initialPage?: MemoryRoute['page'];
  routing?: 'memory' | 'hash' | 'controlled';
  pollIntervalMs?: number;
  persist?: boolean;
  storagePrefix?: string;
  readonly?: boolean;
  theme?: ThemeMode;
  standalone?: boolean;
  className?: string;
  style?: Record<string, string | number>;
  onSelectMemory?: (id: string | null) => void;
  onSpaceChange?: (space: string | null) => void;
  onNavigate?: (route: MemoryRoute) => void;
  onUnauthorized?: () => void;
  onToast?: (toast: { id: number; text: string; quote: string | null; tone: string }) => void;
  children?: unknown;
}

export interface MemoryStudioProps extends Omit<MemoryProviderProps, 'children'> {
  hideHeader?: boolean;
  hideSettings?: boolean;
  enableShortcuts?: boolean;
}

export interface MemoryMapProps extends Omit<MemoryProviderProps, 'children'> {
  height?: number | string;
  selectedId?: string | null;
  glance?: boolean;
  onSelect?: (memory: EnrichedMemory) => void;
  onSelectSpace?: (space: string | null) => void;
}

export interface MemoryAskProps extends Omit<MemoryProviderProps, 'children'> {
  placeholder?: string;
  limit?: number;
  autoFocus?: boolean;
  onSelectHit?: (memory: EnrichedMemory) => void;
}

export interface MemoryListProps extends Omit<MemoryProviderProps, 'children'> {
  hideTabs?: boolean;
  onSelect?: (memory: EnrichedMemory) => void;
}

export interface MemoryCardProps extends Omit<MemoryProviderProps, 'children'> {
  memory: EnrichedMemory;
  wanted?: string[] | null;
  showShelf?: boolean;
  onSelect?: (memory: EnrichedMemory) => void;
}

export interface MemoryReaderProps extends Omit<MemoryProviderProps, 'children'> {
  memoryId?: string | null;
  inline?: boolean;
  onClose?: () => void;
}

export interface MemoryComposerProps extends Omit<MemoryProviderProps, 'children'> {
  inline?: boolean;
  defaultSpace?: string | null;
  initialText?: string;
  initialKind?: 'memory' | 'rule';
  onSaved?: (receipt: unknown) => void;
  onClose?: () => void;
}

export function MemoryProvider(props: MemoryProviderProps): unknown;
export function MemoryStudio(props: MemoryStudioProps): unknown;
export function MemoryMap(props: MemoryMapProps): unknown;
export function MemoryAsk(props: MemoryAskProps): unknown;
export function MemoryList(props: MemoryListProps): unknown;
export function MemoryCard(props: MemoryCardProps): unknown;
export function MemoryReader(props: MemoryReaderProps): unknown;
export function MemoryComposer(props: MemoryComposerProps): unknown;
export function MemoryAttention(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryDigests(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryRules(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryEnginePanel(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryModelsPanel(props: Omit<MemoryProviderProps, 'children'> & { compact?: boolean; title?: string }): unknown;
export function MemoryConnectPanel(props: Omit<MemoryProviderProps, 'children'> & { plain?: boolean }): unknown;
export function MemoryHistoryPanel(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemorySpaceSwitcher(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryCommandPalette(props: Omit<MemoryProviderProps, 'children'>): unknown;
export function MemoryChat(props: Record<string, unknown>): unknown;
export function MemoryCitationBadge(props: Record<string, unknown>): unknown;
export function MemoryReferencesDrawer(props: Record<string, unknown>): unknown;
export function MemoryPdfViewer(props: Record<string, unknown>): unknown;
export function MemoryRecallStep(props: Record<string, unknown>): unknown;
export function MemoryDocuments(props: Record<string, unknown>): unknown;
export function MemoryIngestQueue(props: Record<string, unknown>): unknown;
export function MemoryChunkInspector(props: Record<string, unknown>): unknown;
export function MemoryChunkDebugger(props: Record<string, unknown>): unknown;
export function MemoryImageGallery(props: Record<string, unknown>): unknown;
export function MemoryFaqManager(props: Record<string, unknown>): unknown;
export function MemoryWikiBrowser(props: Record<string, unknown>): unknown;
export function MemoryConnectorList(props: Record<string, unknown>): unknown;
export function MemorySyncLogsDrawer(props: Record<string, unknown>): unknown;
export function MemoryEmbedConfigurator(props: Record<string, unknown>): unknown;
export function MemoryEvalPanel(props: Record<string, unknown>): unknown;

export function useMemoryStore(): MemoryStore;
export function useMemoryClient(): MemoryClient;
export function useMemory<T>(pick: (state: MemoryStoreState) => T): T;
export function useMemoryActions(): MemoryStore['actions'];
