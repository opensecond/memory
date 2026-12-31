export interface MemoryLauncherOptions {
  baseUrl: string;
  channel?: string;
  space?: string;
  tokenEndpoint?: string;
  token?: string;
  label?: string;
  target?: HTMLElement;
}

export function mountMemoryLauncher(options?: MemoryLauncherOptions): { unmount(): void };
