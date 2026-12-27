// @vitest-environment node
import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { RunRequest, RunSummary } from "@failcraft/schema-ts";
import { presetRequest, type SweepField, sweepFields } from "@failcraft/sim-flashsale-ui";
import { expect, test, vi } from "vitest";
import { MAX_WORKERS, type PointResult, poolSize, runPoints } from "@/lib/experiments/pool";
import { buildPoints, type Point } from "@/lib/experiments/sweep";
import { canonical } from "@/lib/workspace/doc";

const base = presetRequest("01-naive-rmw") as RunRequest;
const replicas = sweepFields(base).find((f) => f.id === "box:checkout:replicas") as SweepField;
const pts: Point[] = buildPoints(base, [
  { field: replicas, spec: { kind: "range", from: 1, to: 10, steps: 10 } },
]);

const summaryOf = (req: RunRequest): RunSummary => ({
  end_time_ns: 1,
  engine_version: "0.1.0",
  events_processed: 7,
  output_hash: "0".repeat(16),
  result_hash: canonical(req.params),
  seed: "000000000000002a",
  sim: "flashsale",
  sim_summary: null,
  truncated: false,
});

interface Fake extends EngineClient {
  crashed: boolean;
  disposed: number;
  handles: { req: RunRequest; cancel: ReturnType<typeof vi.fn> }[];
}

/** Resolves each run after a random 0–5 ms; `fail(req)` returns an error message to reject with. */
function fakes(
  opts: { fail?: (req: RunRequest) => string | undefined; crash?: boolean; hang?: boolean } = {},
) {
  const made: Fake[] = [];
  const newClient = vi.fn((): EngineClient => {
    const c: Fake = {
      crashed: false,
      disposed: 0,
      handles: [],
      info: vi.fn(),
      dispose() {
        c.disposed++;
      },
      run(req: RunRequest): RunHandle {
        let reject = (_e: Error) => {};
        const cancel = vi.fn(() => reject(new Error("run cancelled")));
        c.handles.push({ req, cancel });
        const done = new Promise<RunSummary>((res, rej) => {
          reject = rej;
          const message = opts.fail?.(req);
          if (message) {
            setTimeout(() => {
              if (opts.crash) c.crashed = true;
              rej(new Error(message));
            }, 0);
          } else if (!opts.hang) {
            setTimeout(() => res(summaryOf(req)), 1 + Math.random() * 5);
          }
        });
        return { done, cancel };
      },
    };
    made.push(c);
    return c;
  });
  return { made, newClient };
}

const replicasOf = (req: RunRequest) =>
  (req.params as { design: { boxes: { replicas?: number }[] } }).design.boxes[2].replicas;

test("poolSize uses hardwareConcurrency minus one, capped", () => {
  expect(MAX_WORKERS).toBe(4);
  expect([
    poolSize(10, 8),
    poolSize(10, 16),
    poolSize(3, 16),
    poolSize(10, undefined),
    poolSize(10, 1),
  ]).toEqual([4, 4, 3, 1, 1]);
  expect(poolSize(10, 16, 1_000_000)).toBe(1);
  expect(poolSize(10, 16, 250_000)).toBe(4);
});

test("runPoints runs every point once and keeps results by index", async () => {
  const { made, newClient } = fakes();
  const onResult = vi.fn();
  const results = await runPoints(pts, { size: 3, newClient, onResult }).done;
  expect(newClient).toHaveBeenCalledTimes(3);
  const ran = made.flatMap((c) => c.handles.map((h) => replicasOf(h.req)));
  expect(ran.sort((a, b) => (a ?? 0) - (b ?? 0))).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  expect(onResult).toHaveBeenCalledTimes(10);
  results.forEach((r, i) => {
    expect(r).toEqual({
      status: "done",
      result_hash: canonical(pts[i].request.params),
      engine_version: "0.1.0",
      seed: "000000000000002a",
      metrics: expect.objectContaining({ events: 7, orders: null }),
    });
    expect(onResult).toHaveBeenCalledWith(i, r);
  });
});

test("results do not depend on the worker count", async () => {
  const onResult = () => {};
  const one = await runPoints(pts, { size: 1, newClient: fakes().newClient, onResult }).done;
  const four = await runPoints(pts, { size: 4, newClient: fakes().newClient, onResult }).done;
  expect(one).toEqual(four);
});

test("an engine error fails only its point", async () => {
  const message = "checkout: replicas × pool_size must be ≤ 100000";
  const { newClient } = fakes({ fail: (r) => (replicasOf(r) === 3 ? message : undefined) });
  const results = await runPoints(pts, { size: 2, newClient, onResult: () => {} }).done;
  expect(results[2]).toEqual<PointResult>({ status: "error", message });
  expect(results.filter((r) => r?.status === "done")).toHaveLength(9);
  expect(newClient).toHaveBeenCalledTimes(2);
});

test("a crashed worker fails only its point and is replaced", async () => {
  const message = "engine crashed: out of memory";
  const { made, newClient } = fakes({
    fail: (r) => (replicasOf(r) === 1 ? message : undefined),
    crash: true,
  });
  const results = await runPoints(pts, { size: 2, newClient, onResult: () => {} }).done;
  expect(results[0]).toEqual<PointResult>({ status: "error", message });
  expect(results.slice(1).every((r) => r?.status === "done")).toBe(true);
  expect(newClient).toHaveBeenCalledTimes(3);
  expect(made[0].crashed).toBe(true);
  expect(made[0].handles).toHaveLength(1);
  expect(made.map((c) => c.disposed)).toEqual([1, 1, 1]);
});

test("cancel stops new points, cancels running ones and disposes every client", async () => {
  const { made, newClient } = fakes({ hang: true });
  const onResult = vi.fn();
  const sweep = runPoints(pts, { size: 2, newClient, onResult });
  await Promise.resolve();
  sweep.cancel();
  const results = await sweep.done;
  expect(results).toEqual(Array(10).fill(undefined));
  expect(onResult).not.toHaveBeenCalled();
  expect(made.flatMap((c) => c.handles.map((h) => h.cancel.mock.calls.length))).toEqual([1, 1]);
  expect(made.map((c) => c.disposed)).toEqual([1, 1]);
  sweep.cancel(); // a second cancel is harmless
});

test("every client is disposed when the sweep finishes", async () => {
  const { made, newClient } = fakes();
  await runPoints(pts, { size: 4, newClient, onResult: () => {} }).done;
  expect(made.map((c) => c.disposed)).toEqual([1, 1, 1, 1]);
});

test("done never rejects, even when a client cannot be made or onResult throws", async () => {
  const newClient = () => {
    throw new Error("engine client is only available in the browser");
  };
  const results = await runPoints(pts.slice(0, 2), { size: 1, newClient, onResult: () => {} }).done;
  expect(results).toEqual([
    { status: "error", message: "engine client is only available in the browser" },
    { status: "error", message: "engine client is only available in the browser" },
  ]);
  const { made, newClient: ok } = fakes();
  const onResult = () => {
    throw new Error("boom");
  };
  await expect(runPoints(pts, { size: 2, newClient: ok, onResult }).done).resolves.toHaveLength(10);
  expect(made.map((c) => c.disposed)).toEqual([1, 1]);
});
