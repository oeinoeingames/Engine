/** Bytes that may arrive later, or a URL to fetch. */
type Source = string | URL | Response | ArrayBuffer | Uint8Array;

export interface StartOptions {
  /** The game draws here. Its CSS size decides the resolution. */
  canvas: HTMLCanvasElement;
  wasm: Source | WebAssembly.Module | Promise<Source | WebAssembly.Module>;
  /** game.pak, needed only by engine.toml rhythm projects. */
  pack?: Source | Promise<Source>;
  /** Extra wasm import modules declared by the game. `memory` is the game's memory. */
  imports?(memory: () => WebAssembly.Memory): WebAssembly.Imports;
  /** Where saves go. Defaults to localStorage. */
  storage?: Pick<Storage, "getItem" | "setItem">;
  /** false keeps 2D drawing on the CPU. By default a deferred canvas is drawn with WebGL2. */
  gpuQuads?: boolean;
  /** false mixes on the main thread. By default an AudioWorklet mixes where the browser has one. */
  audioWorklet?: boolean;
  /** URL for a video the game opens by path. Defaults to the path itself; "" skips it. */
  video?(path: string): string;
  /** Called once when the game ends, with null after a normal exit. */
  onExit?(error: Error | null): void;
  /** Called when the running game fails. Defaults to console.error. */
  onError?(error: Error): void;
}

export interface Game {
  readonly canvas: HTMLCanvasElement;
  readonly running: boolean;
  readonly stats: {
    frames: number; audioFrames: number; inputDrops: number;
    /** Gaps in main-thread mixing. The worklet cannot observe device gaps. */
    underruns: number;
    /** Whether the worklet is mixing. */
    audioWorklet: boolean;
    /** Music frames the game had not written in time. Counted while the worklet mixes. */
    musicUnderruns: number;
  };
  /** Same as leaving the window on desktop: silent and frozen until resume(). */
  pause(): void;
  resume(): void;
  /** Ask the game to quit and release the canvas, audio and listeners. */
  stop(): void;
}

/** Browsers keep audio muted until the user clicks or presses a key on the page. */
export function start(options: StartOptions): Promise<Game>;
