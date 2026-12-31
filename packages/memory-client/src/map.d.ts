export class Chart {
  constructor(canvas: HTMLCanvasElement, options?: Record<string, unknown>);
  setTheme(): void;
  setView(view: Record<string, unknown>): void;
  setScene(scene: unknown): void;
  frame(focus: Record<string, unknown>): void;
  room(): { left: number; top: number; right: number; bottom: number };
  destroy(): void;
}
export function readTheme(root?: Element | null): Record<string, unknown>;
export function drawPatch(canvas: HTMLCanvasElement, scene: unknown, theme: unknown, opts: Record<string, unknown>): void;
export function buildScene(input: Record<string, unknown>): Record<string, unknown>;
