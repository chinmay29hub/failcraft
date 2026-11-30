// @vitest-environment node
import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { RunRequest, RunSummary } from "@failcraft/schema-ts";
import { presetRequest, type SweepField, sweepFields } from "@failcraft/sim-flashsale-ui";
import { expect, test, vi } from "vitest";
import { poolSize } from "@/lib/experiments/pool";
import { createExperimentStore } from "@/lib/experiments/store";
import { defaultDraft } from "@/lib/experiments/sweep";
import { canonical } from "@/lib/workspace/doc";

const base = presetRequest("01-naive-rmw") as RunRequest;
const fields = sweepFields(base);
const replicas = fields.find((f) => f.id === "box:checkout:replicas") as SweepField;

const summaryOf = (req: RunRequest): RunSummary => ({
  end_time_ns: 1,
  engine_version: "0.1.0",
  events_processed: 7,
  output_hash: "0".repeat(16),
  result_hash: canonical(req.params).slice(0, 16),
  seed: "000000000000002a",
  sim: "flashsale",
  sim_summary: null,
  truncated: false,
});

/** Clients whose runs resolve only when `release()` is called (or hang until cancelled). */
function fakes() {
  const pending: { req: RunRequest; resolve(): void }[] = [];
  const newClient = vi.fn(
    (): EngineClient => ({
      crashed: false,
      info: vi.fn(),
      dispose: vi.fn(),
      run(req: RunRequest): RunHandle {
        let reject = (_e: Error) => {};
        const done = new Promise<RunSummary>((res, rej) => {
          reject = rej;
          pending.push({ req, resolve: () => res(summaryOf(req)) });
        });
        return { done, cancel: () => reject(new Error("run cancelled")) };
      },
    }),
  );
  /** Resolves every waiting run, then lets the pool start the next ones. */
  const release = async () => {
    while (pending.length) {
      for (const p of pending.splice(0)) p.resolve();
      await new Promise((r) => setTimeout(r, 0));
    }
  };
  return { newClient, pending, release };
}

const settle = () => new Promise((r) => setTimeout(r, 0));

function withAxis(newClient: () => EngineClient, hc = 8) {
  const store = createExperimentStore({ newClient, hardwareConcurrency: () => hc });
  store.getState().addAxis(replicas);
  return store;
}

test("a new store starts empty with two metrics", () => {
  const s = createExperimentStore({ newClient: fakes().newClient }).getState();
  expect(s.drafts).toEqual([]);
  expect(s.metrics).toEqual(["oversold", "p99_ns"]);
  expect(s.status).toBe("idle");
  expect(s.error).toBeNull();
});

test("addAxis appends a default draft, at most two; removeAxis drops one", () => {
  const store = createExperimentStore({ newClient: fakes().newClient });
  for (const f of fields.slice(0, 3)) store.getState().addAxis(f);
  expect(store.getState().drafts).toEqual(fields.slice(0, 2).map(defaultDraft));
  store.getState().removeAxis(0);
  expect(store.getState().drafts).toEqual([defaultDraft(fields[1])]);
});

test("setDraft merges a patch, and a new fieldId resets the draft", () => {
  const store = withAxis(fakes().newClient);
  store.getState().setDraft(0, { to: "9" });
  expect(store.getState().drafts[0]).toEqual({ ...defaultDraft(replicas), to: "9" });
  store.getState().setDraft(0, { fieldId: "scenario:buyers.count", steps: "3" });
  expect(store.getState().drafts[0]).toEqual({
    fieldId: "scenario:buyers.count",
    from: "",
    to: "",
    steps: "3",
    values: [],
  });
});

test("start validates drafts and sets an error without running", () => {
  const { newClient } = fakes();
  const store = withAxis(newClient);
  store.getState().setDraft(0, { to: "x" });
  store.getState().start(base, fields);
  expect(store.getState().error).toBe("checkout · Replicas: from, to and steps must be numbers");
  expect(store.getState().status).toBe("idle");
  expect(newClient).not.toHaveBeenCalled();
});

test("start runs the grid and records results as they arrive", async () => {
  const { newClient, pending, release } = fakes();
  const store = withAxis(newClient, 3);
  store.getState().start(base, fields);
  const s = store.getState();
  expect(s.status).toBe("running");
  expect(s.base).toEqual(base);
  expect(s.points.map((p) => p.values)).toEqual([[1], [2], [3], [4]]);
  expect(s.results).toEqual([undefined, undefined, undefined, undefined]);
  expect(s.workers).toBe(poolSize(4, 3));
  expect(s.workers).toBe(2);
  await settle();
  expect(pending).toHaveLength(2);
  pending.splice(0, 1)[0].resolve();
  await settle();
  expect(store.getState().results.filter(Boolean)).toHaveLength(1);
  expect(store.getState().status).toBe("running");
  await release();
  await settle();
  const done = store.getState();
  expect(done.status).toBe("done");
  expect(done.results.every((r) => r?.status === "done")).toBe(true);
  expect(done.error).toBeNull();
});

test("cancel keeps finished points and marks the sweep cancelled", async () => {
  const { newClient, pending } = fakes();
  const store = withAxis(newClient, 2); // one worker
  store.getState().start(base, fields);
  await settle();
  pending.splice(0, 1)[0].resolve();
  await settle();
  store.getState().cancel();
  await settle();
  const s = store.getState();
  expect(s.status).toBe("cancelled");
  expect(s.results[0]?.status).toBe("done");
  expect(s.results.slice(1)).toEqual([undefined, undefined, undefined]);
});

test("start while running is ignored", async () => {
  const { newClient, release } = fakes();
  const store = withAxis(newClient);
  store.getState().start(base, fields);
  const first = store.getState().points;
  store.getState().setDraft(0, { to: "2", steps: "2" });
  store.getState().start(base, fields);
  expect(store.getState().points).toBe(first);
  await release();
  await settle();
  expect(store.getState().status).toBe("done");
  expect(store.getState().results).toHaveLength(4);
});

test("toggleMetric keeps at least one metric", () => {
  const store = createExperimentStore({ newClient: fakes().newClient });
  store.getState().toggleMetric("orders");
  expect(store.getState().metrics).toEqual(["orders", "oversold", "p99_ns"]); // list order
  store.getState().toggleMetric("oversold");
  store.getState().toggleMetric("p99_ns");
  store.getState().toggleMetric("orders");
  expect(store.getState().metrics).toEqual(["orders"]);
});

test("a heavy exact scenario runs one point at a time", () => {
  const heavy = structuredClone(base);
  (heavy.params as { scenario: { buyers: { count: number } } }).scenario.buyers.count = 1_000_000;
  const store = withAxis(fakes().newClient, 16);
  store.getState().start(heavy, sweepFields(heavy));
  expect(store.getState().workers).toBe(1);
});

test("a client that throws synchronously fails every point instead of finishing silently", async () => {
  const newClient = vi.fn((): EngineClient => {
    throw new Error("Worker is not defined");
  });
  const store = withAxis(newClient, 3);
  store.getState().start(base, fields);
  await settle();
  const s = store.getState();
  expect(s.status).toBe("done");
  expect(s.results).toHaveLength(4);
  expect(s.results.filter((r) => r?.status === "error")).toHaveLength(4);
});
