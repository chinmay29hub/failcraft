import type { EngineInfo, RunRequest, RunUpdate } from "@failcraft/schema-ts";

/**
 * Worker message protocol. APPEND-ONLY: add message types or optional fields, never change or
 * remove existing ones. Both sides ignore message types they do not know, so additions are
 * compatible. A breaking change bumps PROTOCOL_VERSION here and in `schema/src/lib.rs`
 * (reported as `EngineInfo.protocol_version`, which the client checks before the first run).
 */
export const PROTOCOL_VERSION = 1;

export type ToWorker =
  | { type: "info"; id: number }
  | { type: "run"; id: number; request: RunRequest }
  | { type: "cancel"; id: number };

export type FromWorker =
  | { type: "info"; id: number; info: EngineInfo }
  | { type: "updates"; id: number; updates: RunUpdate[] }
  | { type: "error"; id: number; message: string }
  /** The engine instance is unusable (a wasm trap); the worker closes itself after sending it. */
  | { type: "fatal"; message: string }
  /**
   * Sampled request tokens (`decodeFrames`). Posted before the same slice's `updates` message,
   * with `buffer` transferred.
   */
  | { type: "frames"; id: number; buffer: ArrayBuffer };
