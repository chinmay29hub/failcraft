import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { BucketSnapshot, RunRequest, RunSummary, RunUpdate } from "@failcraft/schema-ts";
import { beforeEach, expect, test, vi } from "vitest";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import { canonical, toRunRequest } from "@/lib/workspace/doc";
import { params } from "@/lib/workspace/load";
import {
  createRunController,
  errorBox,
  type RunControllerDeps,
} from "@/lib/workspace/run-controller";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, framesBuffer, presetDoc } from "./fixtures";

const metrics = (n: number): BucketSnapshot => ({
  start_ns: (n - 1) * 100_000_000,
  end_ns: n * 100_000_000,
  counters: {},
  gauges: {},
  histograms: {},
});
const summary: RunSummary = {
  end_time_ns: 300_000_000,
  engine_version: ENGINE_VERSION,
  events_processed: 1,
  output_hash: "0".repeat(16),
  result_hash: "0".repeat(16),
  seed: "000000000000002a",
  sim: "flashsale",
  sim_summary: null,
  truncated: false,
};

/** A hand-built engine client: the test drives updates, completion and failure. */
function fakeClient(info = { engine_version: ENGINE_VERSION, sims: ["flashsale"] }) {
  const f = {
    lastRequest: undefined as RunRequest | undefined,
    cancel: vi.fn(),
    onUpdates: (_u: RunUpdate[]) => {},
    onFrames: undefined as ((buf: ArrayBuffer) => void) | undefined,
    resolve: (_s: RunSummary) => {},
    reject: (_e: Error) => {},
    emit: (b: BucketSnapshot) => f.onUpdates([{ type: "metrics", buckets: [b] }]),
    finish: (s: RunSummary) => {
      f.onUpdates([{ type: "done", summary: s }]);
      f.resolve(s);
    },
    fail: (message: string) => f.reject(new Error(message)),
    client: {
      crashed: false,
      info: vi.fn(async () => ({ ...info, protocol_version: 1, schema_version: 1 })),
      dispose() {},
      run(
        req: RunRequest,
        onUpdates: (u: RunUpdate[]) => void,
        onFrames?: (buf: ArrayBuffer) => void,
      ): RunHandle {
        f.lastRequest = req;
        f.onUpdates = onUpdates;
        f.onFrames = onFrames;
        const done = new Promise<RunSummary>((res, rej) => {
          f.resolve = res;
          f.reject = rej;
        });
        return {
          done,
          cancel() {
            f.cancel();
            f.reject(new Error("run cancelled"));
          },
        };
      },
    } satisfies EngineClient,
  };
  return f;
}

const flush = () => new Promise((r) => setTimeout(r, 0));

let fake: ReturnType<typeof fakeClient>;
let store: ReturnType<typeof createWorkspaceStore>;
let frames: (() => void)[];
const frame = () => {
  for (const f of frames.splice(0)) f();
};
const make = (over: Partial<RunControllerDeps> = {}) =>
  createRunController(store, {
    client: () => fake.client,
    schedule: (f) => frames.push(f),
    reducedMotion: () => false,
    ...over,
  });

beforeEach(() => {
  fake = fakeClient();
  store = createWorkspaceStore(presetDoc());
  frames = [];
});

test("run sends the document's request verbatim", () => {
  make().run();
  expect(canonical(fake.lastRequest)).toBe(canonical(toRunRequest(store.getState().doc)));
  expect(store.getState().run.status).toBe("running");
  expect(store.getState().playback.playing).toBe(true);
});

test("updates are batched into one store write per frame", () => {
  const runBuckets = vi.spyOn(store.getState(), "runBuckets");
  make().run();
  fake.emit(metrics(1));
  fake.emit(metrics(2));
  fake.emit(metrics(3));
  expect(runBuckets).not.toHaveBeenCalled();
  frame();
  expect(runBuckets).toHaveBeenCalledTimes(1);
  expect(store.getState().run.buckets).toHaveLength(3);
});

test("a second run while running is ignored", () => {
  const client = vi.fn(() => fake.client);
  make({ client }).run();
  make({ client }).run();
  expect(client).toHaveBeenCalledTimes(1);
});

test("done flushes pending buckets, then reports the run", async () => {
  const onDone = vi.fn();
  make({ onDone }).run();
  fake.emit(metrics(1));
  fake.finish(summary);
  await flush();
  expect(store.getState().run).toMatchObject({ status: "done", buckets: [expect.anything()] });
  expect(onDone).toHaveBeenCalledWith({
    runId: store.getState().run.runId,
    doc: store.getState().doc,
    summary,
    buckets: store.getState().run.buckets,
  });
});

test("cancel mid-run keeps received buckets and ignores the late result", async () => {
  const ctl = make();
  ctl.run();
  fake.emit(metrics(1));
  frame();
  fake.emit(metrics(2));
  ctl.cancel();
  fake.finish(summary);
  await flush();
  frame();
  expect(fake.cancel).toHaveBeenCalledTimes(1);
  expect(store.getState().run).toMatchObject({
    status: "cancelled",
    buckets: [expect.anything(), expect.anything()],
  });
  expect(store.getState().playback.playing).toBe(false);
});

test("engine errors select the named box", async () => {
  make().run();
  fake.fail("checkout: needs exactly one stock_store link");
  await flush();
  expect(store.getState().run).toMatchObject({
    status: "error",
    error: "checkout: needs exactly one stock_store link",
  });
  expect(store.getState().selection).toEqual({ kind: "box", id: "checkout" });
});

test("errorBox matches the id prefix only", () => {
  const ids = ["checkout", "pg"];
  expect(errorBox("checkout: bad", ids)).toBe("checkout");
  expect(errorBox("checkout-1: bad", ids)).toBeUndefined();
  expect(errorBox("design: no buyers", ids)).toBeUndefined();
});

test("a worker crash surfaces and the next run asks for a fresh client", async () => {
  const client = vi.fn(() => fake.client);
  const ctl = make({ client });
  ctl.run();
  fake.fail("engine crashed: boom");
  await flush();
  expect(store.getState().run.error).toMatch(/^engine crashed/);
  expect(store.getState().selection).toBeNull();
  fake = fakeClient();
  ctl.run();
  expect(client).toHaveBeenCalledTimes(2);
  expect(store.getState().run.status).toBe("running");
});

test("reduced motion does not play and jumps to the end after a run", async () => {
  make({ reducedMotion: () => true }).run();
  expect(store.getState().playback.playing).toBe(false);
  fake.emit(metrics(1));
  fake.emit(metrics(2));
  fake.finish(summary);
  await flush();
  expect(store.getState().playback).toMatchObject({ t_ns: 200_000_000, playing: false });
});

test("design issues block the run with the first issue", () => {
  const doc = presetDoc();
  const s = createWorkspaceStore(doc);
  s.getState().removeBox(boxId(doc, "postgres"));
  const client = vi.fn(() => fake.client);
  createRunController(s, { client }).run();
  expect(client).not.toHaveBeenCalled();
  expect(s.getState().run.status).toBe("idle");
  expect(s.getState().notice).toMatchObject({
    tone: "error",
    text: expect.stringContaining("stock"),
  });
  expect(params(s.getState().doc).design.boxes.length).toBeGreaterThan(0);
});

test("checkEngine reports the three outcomes", async () => {
  expect(await make().checkEngine()).toEqual({ ok: true, version: ENGINE_VERSION });
  fake = fakeClient({ engine_version: ENGINE_VERSION, sims: ["toy.single-queue"] });
  expect(await make().checkEngine()).toEqual({
    ok: false,
    reason: `This engine build (v${ENGINE_VERSION}) has no FlashSale simulation.`,
  });
  const boom = () => {
    throw new Error("engine client is only available in the browser");
  };
  expect(await make({ client: boom }).checkEngine()).toEqual({
    ok: false,
    reason:
      "Engine failed to start: engine client is only available in the browser. Reload the page to try again.",
  });
});

test("engine frames reach the current run's token track", async () => {
  const ctl = make();
  ctl.run();
  fake.onFrames?.(
    framesBuffer(
      [
        [0, 1, 0, 0],
        [5, 1, 1, 0],
      ],
      3,
    ),
  );
  const run = store.getState().run;
  expect(run.tokens?.tokenCount).toBeGreaterThan(0);
  expect(run.tokenWeight).toBe(3);
  ctl.cancel();
  fake.onFrames?.(framesBuffer([[0, 2, 0, 0]], 3));
  expect(store.getState().run.tokens?.tokenCount).toBe(1);
});

test("onStart fires when a run starts, and a lazy check does not touch the client", async () => {
  const onStart = vi.fn();
  const client = vi.fn(() => fake.client);
  const ctl = make({ onStart, client });
  expect(await ctl.checkEngine(true)).toEqual({ ok: true, version: ENGINE_VERSION });
  expect(client).not.toHaveBeenCalled();
  ctl.run();
  expect(onStart).toHaveBeenCalledTimes(1);
  expect(client).toHaveBeenCalledTimes(1);
});
