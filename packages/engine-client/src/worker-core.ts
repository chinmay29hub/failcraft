import type { RunRequest, RunUpdate } from "@failcraft/schema-ts";
import type { FromWorker, ToWorker } from "./protocol";

export interface WasmLike {
  engine_info(): string;
  /** Message of the last Rust panic, if any; read after a trap. */
  take_last_panic?(): string | undefined;
  Runner: new (
    json: string,
  ) => {
    step(n: number): string;
    is_done(): boolean;
    /** Sampled token frames recorded since the last call (empty when none). */
    take_frames?(): Uint8Array;
    free?(): void;
  };
}

export interface WorkerOptions {
  /** Events per `step()` call, clamped to [1, u32::MAX]. Default 20_000. */
  chunkEvents?: number;
  /** Step for up to this many ms of wall time, then post the batch and yield. Default 12. */
  sliceMs?: number;
  /** Wall clock in ms (injectable for tests). Default `performance.now()`. */
  now?: () => number;
  /** Yields to the event loop between slices. Default: a MessageChannel self-post (no timer clamp). */
  yieldFn?: (cb: () => void) => void;
  /** Called once the instance is suspect (a wasm trap, or any throw from step/is_done) and every active run is failed. */
  onFatal?: (message: string) => void;
}

export interface WorkerCore {
  handle(m: ToWorker): void;
  /** Posts `message` as an error to every active run and stops them. */
  failAll(message: string): void;
}

const U32_MAX = 4294967295;

/** Runs callbacks on a later task via a MessageChannel; unlike chained setTimeout(0) it is not clamped to ~4 ms. */
function channelYield(): (cb: () => void) => void {
  const queue: (() => void)[] = [];
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = () => queue.shift()?.();
  return (cb) => {
    queue.push(cb);
    port2.postMessage(null);
  };
}
const text = (e: unknown) => String((e as Error)?.message ?? e);

export function createWorkerHandler(
  wasm: WasmLike,
  post: (m: FromWorker, transfer?: Transferable[]) => void,
  opts: WorkerOptions = {},
): WorkerCore {
  // The wasm step() arg is a u32 that wraps, so clamp to an integer in [1, u32::MAX].
  const raw = Math.floor(opts.chunkEvents ?? 20_000);
  const chunk = Math.min(U32_MAX, Math.max(1, Number.isNaN(raw) ? 20_000 : raw));
  const sliceMs = opts.sliceMs ?? 12;
  const now = opts.now ?? (() => performance.now());
  const yieldFn = opts.yieldFn ?? channelYield();
  const active = new Map<number, { free?(): void }>();

  const stop = (id: number) => {
    const runner = active.get(id);
    active.delete(id);
    try {
      runner?.free?.();
    } catch {
      // After a trap the runner stays borrowed and free() throws; the instance is dead anyway.
    }
  };

  const failAll = (message: string) => {
    for (const id of [...active.keys()]) {
      post({ type: "error", id, message });
      stop(id);
    }
  };

  // Error first, then clean up. A trap (or any throw from step/is_done, which never throw by
  // design) poisons the whole instance: fail everything, then onFatal.
  const fail = (id: number, e: unknown, fatal = false) => {
    if (!fatal && !(e instanceof WebAssembly.RuntimeError)) {
      post({ type: "error", id, message: text(e) });
      stop(id);
      return;
    }
    let panic: string | undefined;
    try {
      panic = wasm.take_last_panic?.();
    } catch {}
    const message = `engine crashed: ${panic ?? text(e)}`;
    post({ type: "error", id, message });
    stop(id);
    failAll(message);
    opts.onFatal?.(message);
  };

  const run = (id: number, request: RunRequest) => {
    let runner: InstanceType<WasmLike["Runner"]>;
    try {
      runner = new wasm.Runner(JSON.stringify(request));
    } catch (e) {
      fail(id, e);
      return;
    }
    active.set(id, runner);
    // Time-sliced: step until the slice is used up (or the run ends), post that batch, then
    // yield once so cancel messages get through.
    const tick = () => {
      if (active.get(id) !== runner) return; // cancelled or failed
      const updates: RunUpdate[] = [];
      let finished = false;
      let frames: Uint8Array | undefined;
      try {
        const start = now();
        do {
          const batch = JSON.parse(runner.step(chunk)) as RunUpdate[];
          updates.push(...batch);
          finished = runner.is_done() || batch.some((u) => u.type === "done" || u.type === "error");
        } while (!finished && now() - start < sliceMs);
        frames = runner.take_frames?.();
      } catch (e) {
        // step/is_done never throw by design, so any throw here (a trap, a stack overflow,
        // JSON.parse of the engine payload, ...) means the instance is suspect: fatal.
        fail(id, e, true);
        return;
      }
      if (frames?.byteLength) {
        // Exactly the returned bytes: copy out when the view does not span its whole buffer.
        const whole = frames.byteOffset === 0 && frames.byteLength === frames.buffer.byteLength;
        const buffer = (whole ? frames.buffer : frames.slice().buffer) as ArrayBuffer;
        post({ type: "frames", id, buffer }, [buffer]);
      }
      if (updates.length) post({ type: "updates", id, updates });
      if (finished) stop(id);
      else yieldFn(tick);
    };
    yieldFn(tick);
  };

  const handle = (m: ToWorker) => {
    if (m.type === "info") {
      try {
        post({ type: "info", id: m.id, info: JSON.parse(wasm.engine_info()) });
      } catch (e) {
        fail(m.id, e);
      }
    } else if (m.type === "cancel") {
      stop(m.id);
    } else if (m.type === "run") {
      run(m.id, m.request);
    }
    // Any other type comes from a newer client (append-only protocol): ignore it.
  };

  return { handle, failAll };
}

/**
 * Queues requests until `ready` settles, then replays them through `make()`.
 * If init (or make) fails, every queued and later info/run request gets an error reply
 * instead of hanging forever, then `onFatal` fires (the worker posts `fatal`, so the client
 * marks itself crashed and a fresh worker is created on the next call). A request whose
 * handler throws gets an error reply too, and the rest of the queue still runs.
 */
export function createBootingHandler(
  ready: Promise<unknown>,
  make: () => (m: ToWorker) => void,
  post: (m: FromWorker) => void,
  /** Called after init fails and queued requests are errored: the client must start a fresh worker. */
  onFatal?: (message: string) => void,
): (m: ToWorker) => void {
  let handler: ((m: ToWorker) => void) | undefined;
  let failure: string | undefined;
  const queue: ToWorker[] = [];
  const reply = (m: ToWorker, message: string) => {
    if (m.type === "info" || m.type === "run") post({ type: "error", id: m.id, message });
  };
  const dispatch = (h: (m: ToWorker) => void, m: ToWorker) => {
    try {
      h(m);
    } catch (e) {
      reply(m, text(e));
    }
  };
  ready.then(make).then(
    (h) => {
      handler = h;
      for (const m of queue.splice(0)) dispatch(h, m);
    },
    (e) => {
      failure = `engine failed to load: ${text(e)}`;
      for (const m of queue.splice(0)) reply(m, failure);
      onFatal?.(failure);
    },
  );
  return (m) => {
    if (handler) dispatch(handler, m);
    else if (failure !== undefined) reply(m, failure);
    else queue.push(m);
  };
}
