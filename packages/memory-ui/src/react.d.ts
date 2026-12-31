import type { CSSProperties, FC, ReactNode } from 'react';
import type {
  MemoryClient,
  MemoryStore,
  MemoryStoreState,
  RecallHit,
  SpaceSummary,
} from '@opensecond/memory-client';
import type {
  MemoryAskProps,
  MemoryCardProps,
  MemoryComposerProps,
  MemoryListProps,
  MemoryMapProps,
  MemoryProviderProps as BaseProviderProps,
  MemoryReaderProps,
  MemoryStudioProps,
} from './index.d.ts';

export interface ReactMemoryProviderProps extends Omit<BaseProviderProps, 'children' | 'style'> {
  style?: CSSProperties;
  children?: ReactNode;
}

export const MemoryProvider: FC<ReactMemoryProviderProps>;
export const MemoryStudio: FC<Omit<MemoryStudioProps, 'style'> & { style?: CSSProperties }>;
export const MemoryMap: FC<Omit<MemoryMapProps, 'style'> & { style?: CSSProperties }>;
export const MemoryAsk: FC<Omit<MemoryAskProps, 'style'> & { style?: CSSProperties }>;
export const MemoryList: FC<Omit<MemoryListProps, 'style'> & { style?: CSSProperties }>;
export const MemoryCard: FC<Omit<MemoryCardProps, 'style'> & { style?: CSSProperties }>;
export const MemoryReader: FC<Omit<MemoryReaderProps, 'style'> & { style?: CSSProperties }>;
export const MemoryComposer: FC<Omit<MemoryComposerProps, 'style'> & { style?: CSSProperties }>;
export const MemoryAttention: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemoryDigests: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemoryRules: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemoryEnginePanel: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemoryModelsPanel: FC<Omit<ReactMemoryProviderProps, 'children'> & { compact?: boolean; title?: string }>;
export const MemoryConnectPanel: FC<Omit<ReactMemoryProviderProps, 'children'> & { plain?: boolean }>;
export const MemoryHistoryPanel: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemorySpaceSwitcher: FC<Omit<ReactMemoryProviderProps, 'children'>>;
export const MemoryCommandPalette: FC<Omit<ReactMemoryProviderProps, 'children'>>;

export function useMemoryStore(): MemoryStore;
export function useMemoryClient(): MemoryClient;
export function useMemoryState<T = MemoryStoreState>(selector?: (state: MemoryStoreState) => T): T;
export function useMemorySpaces(): SpaceSummary[];
export function useMemoryRecall(
  query: string,
  options?: { space?: string; limit?: number; debounceMs?: number },
): { hits: RecallHit[]; loading: boolean; elapsedMs: number | null; error: Error | null };

export const MemoryChat: React.FC<Record<string, unknown>>;
export const MemoryCitationBadge: React.FC<Record<string, unknown>>;
export const MemoryReferencesDrawer: React.FC<Record<string, unknown>>;
export const MemoryPdfViewer: React.FC<Record<string, unknown>>;
export const MemoryRecallStep: React.FC<Record<string, unknown>>;
export const MemoryDocuments: React.FC<Record<string, unknown>>;
export const MemoryIngestQueue: React.FC<Record<string, unknown>>;
export const MemoryChunkInspector: React.FC<Record<string, unknown>>;
export const MemoryChunkDebugger: React.FC<Record<string, unknown>>;
export const MemoryImageGallery: React.FC<Record<string, unknown>>;
export const MemoryFaqManager: React.FC<Record<string, unknown>>;
export const MemoryWikiBrowser: React.FC<Record<string, unknown>>;
export const MemoryConnectorList: React.FC<Record<string, unknown>>;
export const MemorySyncLogsDrawer: React.FC<Record<string, unknown>>;
export const MemoryEmbedConfigurator: React.FC<Record<string, unknown>>;
export const MemoryEvalPanel: React.FC<Record<string, unknown>>;
