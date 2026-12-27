import type { EngineInfo, RunRequest, RunSummary, RunUpdate } from "@failcraft/schema-ts";
import { type FromWorker, PROTOCOL_VERSION, type ToWorker } from "./protocol";

export * from "./frames";

export interface WorkerLike {
  postMessage(m: ToWorker): void;
  addEventListener(t: "message", f: (e: { data: FromWorker }) => void): void;
  /** The worker failed to load, threw, or sent an undecodable message: the client is dead. */
  addEventListener(t: "error" | "messageerror", f: (e: unknown) => void): void;
  terminate(): void;
}

export interface RunHandle {
  done: Promise<RunSummary>;
  cancel(): void;
}

export interface EngineClient {
  /** Engine info, fetched once and cached; rejects if the worker speaks another protocol. */
  info(): Promise<EngineInfo>;
  /** Waits for `info()` (the protocol check) before posting the run. */
  run(
    req: RunRequest,
    onUpdates: (u: RunUpdate[]) => void,
    /** Sampled token frames (`decodeFrames`), delivered before the same slice's updates. */
    onFrames?: (buffer: ArrayBuffer) => void,
  ): RunHandle;
  dispose(): void;
  /**
   * True once the worker died (including a failed wasm boot); every call then rejects. Create a
   * new client to recover. Each recreate spawns a new worker, so after a persistent boot failure
   * consumers must not recreate and retry on every render.
   */
  readonly crashed: boolean;
}

interface Pending {
  onInfo?: (i: EngineInfo) => void;
  onUpdates?: (u: RunUpdate[]) => void;
  onFrames?: (buffer: ArrayBuffer) => void;
  reject: (e: Error) => void;
  resolveDone?: (s: RunSummary) => void;
}

export function createEngineClient(worker: WorkerLike): EngineClient {
  let nextId = 1;
  /** Set once the client is unusable: the reason every later call rejects with. */
  let dead: string | undefined;
  let crashed = false;
  let handshake: Promise<EngineInfo> | undefined;
  const pending = new Map<number, Pending>();

  const shutdown = (reason: string) => {
    dead = reason;
    worker.terminate();
    for (const p of pending.values()) p.reject(new Error(reason));
    pending.clear();
  };
  const crash = (reason: string) => {
    if (dead) return;
    crashed = true;
    shutdown(reason);
  };

  worker.addEventListener("message", ({ data: m }) => {
    if (m.type === "fatal") {
      crash(m.message);
      return;
    }
    const p = pending.get(m.id);
    if (!p) return; // cancelled, settled or unknown id
    if (m.type === "info") {
      pending.delete(m.id);
      p.onInfo?.(m.info);
    } else if (m.type === "error") {
      pending.delete(m.id);
      p.reject(new Error(m.message));
    } else if (m.type === "frames") {
      if (m.buffer instanceof ArrayBuffer) {
        try {
          p.onFrames?.(m.buffer);
        } catch (e) {
          console.error("engine-client: onFrames callback threw", e);
        }
      }
    } else if (m.type === "updates") {
      // A throwing consumer must not stall the run: log it and keep processing the batch.
      try {
        p.onUpdates?.(m.updates);
      } catch (e) {
        console.error("engine-client: onUpdates callback threw", e);
      }
      for (const u of m.updates) {
        if (u.type === "done") {
          pending.delete(m.id);
          p.resolveDone?.(u.summary);
        } else if (u.type === "error") {
          pending.delete(m.id);
          p.reject(new Error(u.message));
        }
      }
    }
    // Any other type comes from a newer worker (append-only protocol): ignore it.
  });
  worker.addEventListener("error", (e) => {
    const detail = (e as { message?: unknown } | null)?.message;
    crash(`engine crashed: ${detail || "the worker failed to load or threw"}`);
  });
  worker.addEventListener("messageerror", () => {
    crash("engine crashed: undecodable message from the worker");
  });

  const info = (): Promise<EngineInfo> => {
    if (dead) return Promise.reject(new Error(dead));
    handshake ??= new Promise<EngineInfo>((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { onInfo: resolve, reject });
      worker.postMessage({ type: "info", id });
    }).then((i) => {
      if (i.protocol_version !== PROTOCOL_VERSION) {
        throw new Error(
          `engine protocol mismatch: worker speaks ${i.protocol_version}, client needs ${PROTOCOL_VERSION}`,
        );
      }
      return i;
    });
    return handshake;
  };

  return {
    info,
    run(request, onUpdates, onFrames) {
      if (dead) return { done: Promise.reject(new Error(dead)), cancel() {} };
      const id = nextId++;
      const done = new Promise<RunSummary>((resolveDone, reject) => {
        pending.set(id, { onUpdates, onFrames, resolveDone, reject });
      });
      info().then(
        () => {
          if (!pending.has(id)) return;
          try {
            worker.postMessage({ type: "run", id, request });
          } catch (e) {
            // e.g. DataCloneError for non-cloneable params: fail this run only.
            const p = pending.get(id);
            pending.delete(id);
            p?.reject(e as Error);
          }
        },
        (e: Error) => {
          const p = pending.get(id);
          pending.delete(id);
          p?.reject(e);
        },
      );
      return {
        done,
        cancel() {
          const p = pending.get(id);
          if (!p) return;
          pending.delete(id);
          worker.postMessage({ type: "cancel", id });
          p.reject(new Error("run cancelled"));
        },
      };
    },
    dispose() {
      if (!dead) shutdown("engine client disposed");
    },
    get crashed() {
      return crashed;
    },
  };
}
