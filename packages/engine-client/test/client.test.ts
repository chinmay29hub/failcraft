import { readdirSync, readFileSync } from "node:fs";
import type { RunRequest } from "@failcraft/schema-ts";
import { beforeAll, describe, expect, test, vi } from "vitest";
import * as wasm from "../../engine-wasm/pkg/failcraft_engine_wasm.js";
import { createEngineClient } from "../src/client";
import { decodeFrames, type TokenFrames } from "../src/frames";
import { type FromWorker, PROTOCOL_VERSION, type ToWorker } from "../src/protocol";
import {
  createBootingHandler,
  createWorkerHandler,
  type WasmLike,
  type WorkerOptions,
} from "../src/worker-core";

interface GoldenCase {
  name: string;
  request: RunRequest;
  result_hash: string;
  output_hash: string;
  events_processed: number;
  engine_version: string;
}

const goldenDir = new URL("../../../testdata/goldens/", import.meta.url);
const goldens: GoldenCase[] = readdirSync(goldenDir)
  .filter((f) => f.endsWith(".json"))
  .sort()
  .flatMap((f) =>
    (JSON.parse(readFileSync(new URL(f, goldenDir), "utf8")) as { cases: GoldenCase[] }).cases.map(
      (c) => ({ ...c, name: `${f}: ${c.name}` }),
    ),
  );
const toyCase = (() => {
  const c = goldens.find((g) => g.request.sim === "toy.single-queue");
  if (!c) throw new Error("no toy.single-queue golden case");
  return c;
})();
const base = toyCase.request;
const flashCase = (() => {
  const c = goldens.find((g) => g.name.startsWith("flashsale-presets.json:"));
  if (!c) throw new Error("no flashsale golden case");
  return c;
})();

type Listener = (e: never) => void;

/** A WorkerLike whose events tests can fire by hand. */
function manualWorker(onPost: (m: ToWorker) => void = () => {}) {
  const listeners: Record<string, Listener[]> = {};
  return {
    postMessage: (m: ToWorker) => onPost(m),
    addEventListener: (t: string, f: Listener) => {
      listeners[t] = [...(listeners[t] ?? []), f];
    },
    terminate: vi.fn(),
    emit: (t: string, e: unknown) => {
      for (const f of listeners[t] ?? []) f(e as never);
    },
  };
}

/** In-process worker: the real worker core (and real wasm unless `engine` is given). */
function fakeWorker(opts: WorkerOptions = {}, engine: WasmLike = wasm) {
  const w = manualWorker((m) => core.handle(m));
  const core = createWorkerHandler(engine, (data) => w.emit("message", { data }), {
    ...opts,
    // What worker.ts does on a trap (it then closes itself).
    onFatal: (message) => w.emit("message", { data: { type: "fatal", message } }),
  });
  return w;
}

beforeAll(() => {
  wasm.initSync({
    module: readFileSync(
      new URL("../../engine-wasm/pkg/failcraft_engine_wasm_bg.wasm", import.meta.url),
    ),
  });
});

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe("engine client", () => {
  test("info() resolves engine info in this protocol", async () => {
    const info = await createEngineClient(fakeWorker()).info();
    expect(info.engine_version).toBe(toyCase.engine_version);
    expect(info.protocol_version).toBe(PROTOCOL_VERSION);
  });

  for (const g of goldens) {
    // The full Flow lottery exercises the draw and all notice probes for SNKRS mini.
    const options =
      g.name === "flashsale-flow.json: flow-preset-10-lottery-seed42" ? { timeout: 60_000 } : {};
    test(`golden ${g.name} matches`, options, async () => {
      const s = await createEngineClient(fakeWorker()).run(g.request, () => {}).done;
      expect(s.result_hash).toBe(g.result_hash);
      expect(s.output_hash).toBe(g.output_hash);
      expect(s.events_processed).toBe(g.events_processed);
    });
  }

  test("updates arrive incrementally", async () => {
    const c = createEngineClient(fakeWorker({ chunkEvents: 5_000, sliceMs: 0 }));
    let batches = 0;
    await c.run(base, () => {
      batches++;
    }).done;
    expect(batches).toBeGreaterThanOrEqual(3);
  });

  test("cancel stops updates and rejects done", async () => {
    const c = createEngineClient(fakeWorker({ chunkEvents: 1_000, sliceMs: 0 }));
    const req = { ...base, duration_ms: 3_600_000 };
    let n = 0;
    let atCancel = -1;
    const h = c.run(req, () => {
      n++;
      if (atCancel < 0) {
        atCancel = n;
        h.cancel();
      }
    });
    const rejected = expect(h.done).rejects.toThrow(/cancelled/);
    await sleep(100);
    await rejected;
    expect(n).toBe(atCancel);
  });

  test("runaway sim finishes truncated", async () => {
    const req = {
      ...base,
      duration_ms: 3_600_000,
      params: { arrival_rate_per_s: 2000, service_rate_per_s: 1000 },
      options: { ...base.options, max_events: 100_000 },
    };
    const s = await createEngineClient(fakeWorker()).run(req, () => {}).done;
    expect(s.truncated).toBe(true);
  });

  test("bad request surfaces error", async () => {
    const c = createEngineClient(fakeWorker());
    await expect(c.run({ ...base, sim: "nope" }, () => {}).done).rejects.toThrow(/unknown sim/);
  });

  test("dispose rejects pending runs", async () => {
    const c = createEngineClient(fakeWorker({ chunkEvents: 1_000 }));
    const h = c.run({ ...base, duration_ms: 3_600_000 }, () => {});
    c.dispose();
    await expect(h.done).rejects.toThrow(/disposed/);
  });

  test("after dispose, run() and info() reject without posting", async () => {
    const w = fakeWorker();
    const post = vi.spyOn(w, "postMessage");
    const c = createEngineClient(w);
    c.dispose();
    await expect(c.run(base, () => {}).done).rejects.toThrow(/disposed/);
    await expect(c.info()).rejects.toThrow(/disposed/);
    expect(post).not.toHaveBeenCalled();
  });

  test("a throwing onUpdates callback is logged and does not break the run", async () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const c = createEngineClient(fakeWorker());
    const s = await c.run(base, () => {
      throw new Error("boom");
    }).done;
    expect(s.result_hash).toBe(toyCase.result_hash);
    expect(err).toHaveBeenCalled();
    err.mockRestore();
  });

  test("a worker speaking another protocol is refused before any run", async () => {
    const info = { ...JSON.parse(wasm.engine_info()), protocol_version: PROTOCOL_VERSION + 1 };
    const w = fakeWorker({}, { engine_info: () => JSON.stringify(info), Runner: wasm.Runner });
    const post = vi.spyOn(w, "postMessage");
    const c = createEngineClient(w);
    await expect(c.run(base, () => {}).done).rejects.toThrow(/protocol mismatch/);
    await expect(c.info()).rejects.toThrow(/protocol mismatch/);
    expect(post.mock.calls.map(([m]) => m.type)).toEqual(["info"]);
  });

  test("unknown message types are ignored by the client", async () => {
    const w = fakeWorker();
    const post = w.postMessage;
    w.postMessage = (m) => {
      if (m.type === "run") {
        w.emit("message", { data: { type: "frames", id: m.id } });
        w.emit("message", { data: { type: "from-the-future", id: m.id } });
      }
      post(m);
    };
    const s = await createEngineClient(w).run(base, () => {}).done;
    expect(s.result_hash).toBe(toyCase.result_hash);
  });

  test.each([
    ["error", { message: "worker.js: 404" }, "engine crashed: worker.js: 404"],
    ["messageerror", {}, "engine crashed: undecodable message from the worker"],
  ])("a worker %s event fails pending and later calls", async (type, event, message) => {
    const w = manualWorker(); // never answers
    const c = createEngineClient(w);
    const info = c.info();
    const run = c.run(base, () => {}).done;
    w.emit(type, event);
    await expect(info).rejects.toThrow(message);
    await expect(run).rejects.toThrow(message);
    expect(c.crashed).toBe(true);
    expect(w.terminate).toHaveBeenCalled();
    await expect(c.info()).rejects.toThrow(message);
    await expect(c.run(base, () => {}).done).rejects.toThrow(message);
  });

  test("a wasm trap fails every run, without a throw escaping, and kills the client", async () => {
    let frees = 0;
    class TrappingRunner {
      step(): string {
        throw new WebAssembly.RuntimeError("unreachable");
      }
      is_done() {
        return false;
      }
      free() {
        frees++;
        throw new Error("attempted to take ownership of Rust value while it was borrowed");
      }
    }
    const panic = "panicked at src/lib.rs:1:1:\nboom";
    const engine = {
      engine_info: wasm.engine_info,
      take_last_panic: () => panic,
      Runner: TrappingRunner,
    };
    const c = createEngineClient(fakeWorker({}, engine));
    const first = c.run(base, () => {}).done;
    const second = c.run(base, () => {}).done;
    await expect(first).rejects.toThrow(`engine crashed: ${panic}`);
    await expect(second).rejects.toThrow(`engine crashed: ${panic}`);
    expect(frees).toBe(2);
    expect(c.crashed).toBe(true);
    await expect(c.run(base, () => {}).done).rejects.toThrow(/engine crashed/);
  });

  test("a postMessage that throws for run rejects done and leaves nothing pending", async () => {
    const boom = new Error("DataCloneError: params not cloneable");
    const w = manualWorker((m) => {
      if (m.type === "info") {
        w.emit("message", {
          data: { type: "info", id: m.id, info: JSON.parse(wasm.engine_info()) },
        });
      } else if (m.type === "run") throw boom;
    });
    const c = createEngineClient(w);
    await expect(c.run(base, () => {}).done).rejects.toBe(boom);
    expect(c.crashed).toBe(false);
  }, 1_000);

  test("a wasm boot failure crashes the client so a fresh one gets created", async () => {
    const w = manualWorker((m) => handle(m));
    const handle = createBootingHandler(
      Promise.reject(new Error("no wasm")),
      () => () => {},
      (data) => w.emit("message", { data }),
      (message) => w.emit("message", { data: { type: "fatal", message } }),
    );
    const c = createEngineClient(w);
    await expect(c.info()).rejects.toThrow(/engine failed to load: no wasm/);
    expect(c.crashed).toBe(true);
    expect(w.terminate).toHaveBeenCalled();
    await expect(c.run(base, () => {}).done).rejects.toThrow(/engine failed to load: no wasm/);
  });

  test.each([
    [
      "step",
      {
        step: () => {
          throw new Error("Maximum call stack size exceeded");
        },
        is_done: () => false,
      },
    ],
    [
      "is_done",
      {
        step: () => "[]",
        is_done: () => {
          throw new Error("recursive use of an object");
        },
      },
    ],
  ])("a plain throw from %s is fatal for every run", async (_name, runner) => {
    const engine = {
      engine_info: wasm.engine_info,
      Runner: class {
        step = runner.step;
        is_done = runner.is_done;
      },
    };
    const c = createEngineClient(fakeWorker({}, engine));
    const first = c.run(base, () => {}).done;
    const second = c.run(base, () => {}).done;
    await expect(first).rejects.toThrow(/engine crashed: .+/);
    await expect(second).rejects.toThrow(/engine crashed: .+/);
    expect(c.crashed).toBe(true);
  });

  test("a throwing Runner constructor is a per-request error, not fatal", async () => {
    const engine = {
      engine_info: wasm.engine_info,
      Runner: class {
        constructor() {
          throw new Error("bad params");
        }
        step() {
          return "[]";
        }
        is_done() {
          return true;
        }
      },
    };
    const c = createEngineClient(fakeWorker({}, engine));
    await expect(c.run(base, () => {}).done).rejects.toThrow("bad params");
    expect(c.crashed).toBe(false);
    await expect(c.info()).resolves.toBeDefined();
  });
});

describe("worker core", () => {
  test("slices yield through the injected scheduler", async () => {
    let yields = 0;
    let steps = 0;
    const out: FromWorker[] = [];
    const core = createWorkerHandler(
      {
        engine_info: () => "{}",
        Runner: class {
          step() {
            steps++;
            return "[]";
          }
          is_done() {
            return steps === 3;
          }
        },
      },
      (m) => out.push(m),
      {
        sliceMs: 0,
        yieldFn: (cb) => {
          yields++;
          queueMicrotask(cb);
        },
      },
    );
    core.handle({ type: "run", id: 1, request: base });
    await sleep(5);
    expect(steps).toBe(3);
    expect(yields).toBe(3); // initial yield + one after each of the first two slices
  });
  test("steps are time-sliced: one batch per slice", async () => {
    let clock = 0;
    let steps = 0;
    const batches: number[] = [];
    const core = createWorkerHandler(
      {
        engine_info: () => "{}",
        Runner: class {
          step() {
            steps++;
            return JSON.stringify([{ type: "progress", now_ns: steps, events_processed: steps }]);
          }
          is_done() {
            return steps === 9;
          }
        },
      },
      (m) => {
        if (m.type === "updates") batches.push(m.updates.length);
      },
      { sliceMs: 12, now: () => (clock += 5) }, // each step "takes" 5 ms
    );
    core.handle({ type: "run", id: 1, request: base });
    await sleep(50);
    expect(batches).toEqual([3, 3, 3]);
  });

  test("an unknown request type is ignored, not run", async () => {
    const built: string[] = [];
    const posted: FromWorker[] = [];
    const core = createWorkerHandler(
      {
        engine_info: () => "{}",
        Runner: class {
          constructor(json: string) {
            built.push(json);
          }
          step() {
            return "[]";
          }
          is_done() {
            return true;
          }
        },
      },
      (m) => posted.push(m),
    );
    core.handle({ type: "frames", id: 1 } as unknown as ToWorker);
    await sleep(5);
    expect(built).toEqual([]);
    expect(posted).toEqual([]);
  });

  test("chunkEvents is clamped into u32 range", async () => {
    const seen: number[] = [];
    const core = createWorkerHandler(
      {
        engine_info: () => "{}",
        Runner: class {
          step(n: number) {
            seen.push(n);
            return "[]";
          }
          is_done() {
            return true;
          }
        },
      },
      () => {},
      { chunkEvents: 2 ** 40 },
    );
    core.handle({ type: "run", id: 1, request: base });
    await sleep(20);
    expect(seen).toEqual([4294967295]);
  });
});

describe("booting handler", () => {
  const run = { type: "run", id: 7, request: base } as const;

  test("init failure errors queued and later requests", async () => {
    const out: FromWorker[] = [];
    const h = createBootingHandler(
      Promise.reject(new Error("no wasm")),
      () => () => {},
      (m) => out.push(m),
    );
    h(run); // queued before init settles
    h({ type: "info", id: 8 });
    await sleep(5);
    h({ type: "run", id: 9, request: base }); // after failure
    expect(out).toEqual(
      [7, 8, 9].map((id) => ({ type: "error", id, message: "engine failed to load: no wasm" })),
    );
  });

  test("queued requests replay in order once init succeeds", async () => {
    const seen: number[] = [];
    const h = createBootingHandler(
      Promise.resolve(),
      () => (m) => seen.push(m.id),
      () => {},
    );
    h(run);
    h({ type: "info", id: 8 });
    await sleep(5);
    h({ type: "info", id: 9 });
    expect(seen).toEqual([7, 8, 9]);
  });

  test("a throwing handler errors that request and the rest of the queue still runs", async () => {
    const out: FromWorker[] = [];
    const seen: number[] = [];
    const h = createBootingHandler(
      Promise.resolve(),
      () => (m) => {
        if (m.id === 7) throw new Error("bad request 7");
        seen.push(m.id);
      },
      (m) => out.push(m),
    );
    h(run); // replayed after init: throws
    h({ type: "info", id: 8 });
    await sleep(5);
    h(run); // live: throws again
    expect(seen).toEqual([8]);
    expect(out).toEqual([
      { type: "error", id: 7, message: "bad request 7" },
      { type: "error", id: 7, message: "bad request 7" },
    ]);
  });
});

describe("frames", () => {
  const req = { ...flashCase.request, duration_ms: 1000 };
  /** Runs `req` and returns every raw frames buffer plus the order of frames/done callbacks. */
  async function collect(r: RunRequest = req) {
    const order: string[] = [];
    const bufs: ArrayBuffer[] = [];
    const h = createEngineClient(fakeWorker()).run(
      r,
      (us) => us.some((u) => u.type === "done") && order.push("done"),
      (buf) => {
        order.push("frames");
        bufs.push(buf);
      },
    );
    await h.done;
    return { order, bufs };
  }
  const bytes = (bufs: ArrayBuffer[]) => bufs.flatMap((b) => [...new Uint8Array(b)]);

  test("frames arrive before done and decode to time-ordered tokens", async () => {
    const { order, bufs } = await collect();
    const chunks: TokenFrames[] = bufs.map(decodeFrames);
    expect(chunks.length).toBeGreaterThan(0);
    expect(order.lastIndexOf("frames")).toBeLessThan(order.indexOf("done"));
    const t = chunks.flatMap((c) => [...c.t_ns]);
    expect(t).toEqual([...t].sort((a, b) => a - b));
    expect(chunks.every((c) => c.weight === 1)).toBe(true);
  });

  test("the same request gives byte-identical frames", async () => {
    const a = bytes((await collect()).bufs);
    expect(a.length).toBeGreaterThan(0);
    expect(bytes((await collect()).bufs)).toEqual(a);
  });

  test("the toy sim sends no frames", async () => {
    const onFrames = vi.fn();
    await createEngineClient(fakeWorker()).run(base, () => {}, onFrames).done;
    expect(onFrames).not.toHaveBeenCalled();
  });

  test("the worker transfers each frames buffer", async () => {
    const post = vi.fn();
    const core = createWorkerHandler(wasm, post, {});
    core.handle({ type: "run", id: 1, request: req });
    const isDone = ([m]: unknown[]) => {
      const msg = m as FromWorker;
      return msg.type === "updates" && msg.updates.some((u) => u.type === "done");
    };
    while (!post.mock.calls.some(isDone)) await sleep(5);
    const frames = post.mock.calls.filter(([m]) => m.type === "frames");
    expect(frames.length).toBeGreaterThan(0);
    for (const [m, transfer] of frames) expect(transfer).toEqual([m.buffer]);
  });

  test("a throwing onFrames callback is logged and does not break the run", async () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    const s = await createEngineClient(fakeWorker()).run(
      req,
      () => {},
      () => {
        throw new Error("boom");
      },
    ).done;
    expect(s.result_hash).toBeTruthy();
    expect(err).toHaveBeenCalledWith("engine-client: onFrames callback threw", expect.any(Error));
    err.mockRestore();
  });

  test("frames for a cancelled run are dropped", async () => {
    const w = fakeWorker();
    const onFrames = vi.fn();
    const h = createEngineClient(w).run(req, () => {}, onFrames);
    h.done.catch(() => {});
    h.cancel();
    w.emit("message", { data: { type: "frames", id: 2, buffer: new ArrayBuffer(16) } });
    await sleep(20);
    expect(onFrames).not.toHaveBeenCalled();
  });

  test("a frames message without a buffer is not delivered", async () => {
    const w = manualWorker();
    const onFrames = vi.fn();
    const h = createEngineClient(w).run(base, () => {}, onFrames);
    h.done.catch(() => {});
    w.emit("message", { data: { type: "info", id: 1, info: JSON.parse(wasm.engine_info()) } });
    await sleep(5);
    w.emit("message", { data: { type: "frames", id: 2 } });
    expect(onFrames).not.toHaveBeenCalled();
  });

  test("a throwing take_frames is fatal like step", async () => {
    const out: FromWorker[] = [];
    const onFatal = vi.fn();
    const core = createWorkerHandler(
      {
        engine_info: () => "{}",
        Runner: class {
          step() {
            return "[]";
          }
          is_done() {
            return true;
          }
          take_frames(): Uint8Array {
            throw new Error("frames broke");
          }
        },
      },
      (m) => out.push(m),
      { onFatal },
    );
    core.handle({ type: "run", id: 1, request: base });
    await sleep(20);
    expect(out).toEqual([{ type: "error", id: 1, message: "engine crashed: frames broke" }]);
    expect(onFatal).toHaveBeenCalled();
  });

  test("decodeFrames rejects a bad magic and a truncated buffer", () => {
    expect(() => decodeFrames(new ArrayBuffer(16))).toThrow("frames: bad magic");
    const h = new Uint8Array(16);
    h.set([0x46, 0x43, 0x54, 0x31]);
    new DataView(h.buffer).setUint32(4, 2, true);
    expect(() => decodeFrames(h.buffer)).toThrow("frames: truncated");
  });
});
