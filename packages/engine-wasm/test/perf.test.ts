// Spec 8.4 budgets. Skipped unless FAILCRAFT_PERF=1 (wall-clock tests are flaky on shared CI).
// FAILCRAFT_PERF_SLACK multiplies every budget, for slower machines.
import { readFileSync } from "node:fs";
import { beforeAll, describe, expect, test } from "vitest";
import { initSync, Runner } from "../pkg/failcraft_engine_wasm.js";

const SLACK = Number(process.env.FAILCRAFT_PERF_SLACK ?? "1");

interface Summary {
  result_hash: string;
  events_processed: number;
}
type Req = {
  params: {
    scenario: {
      buyers: { count: number; arrival: { window_ms: number } };
      skus: { stock: number }[];
    };
  };
  duration_ms: number;
  options: { bucket_ms: number };
};

const goldens = JSON.parse(
  readFileSync(
    new URL("../../../testdata/goldens/flashsale-presets.json", import.meta.url),
    "utf8",
  ),
) as { cases: { name: string; request: Req; result_hash: string }[] };
const golden = goldens.cases.find((c) => c.name === "preset-04-conditional-update-seed42");
if (!golden) throw new Error("golden preset-04-conditional-update-seed42 not found");

let memory: WebAssembly.Memory;
beforeAll(() => {
  memory = initSync({
    module: readFileSync(new URL("../pkg/failcraft_engine_wasm_bg.wasm", import.meta.url)),
  }).memory;
});

// Times Runner construction until the done update.
function timed(request: unknown): { ms: number; summary: Summary } {
  const t0 = performance.now();
  const r = new Runner(JSON.stringify(request));
  let summary: Summary | undefined;
  try {
    while (!r.is_done()) {
      for (const u of JSON.parse(r.step(100_000)) as { type: string; summary?: Summary }[])
        if (u.type === "done") summary = u.summary;
    }
  } finally {
    r.free();
  }
  if (!summary) throw new Error("run finished without a done update");
  return { ms: performance.now() - t0, summary };
}

describe.skipIf(!process.env.FAILCRAFT_PERF)("engine performance budgets", () => {
  test("default 2,000-buyer scenario runs in under 200 ms", () => {
    const runs = Array.from({ length: 5 }, () => timed(golden.request));
    const times = runs.map((r) => r.ms).sort((a, b) => a - b);
    console.log(`2k buyers (ms): ${times.map((t) => t.toFixed(1)).join(", ")}`);
    expect(runs[0].summary.result_hash).toBe(golden.result_hash);
    expect(times[2]).toBeLessThan(200 * SLACK);
  });

  test("1M buyers on the exact engine run in at most 10 s with bounded memory", () => {
    const req = structuredClone(golden.request);
    req.params.scenario.buyers.count = 1_000_000;
    req.params.scenario.skus[0].stock = 250_000;
    req.params.scenario.buyers.arrival.window_ms = 60_000;
    req.duration_ms = 120_000;
    req.options.bucket_ms = 1000;
    const { ms, summary } = timed(req);
    const mib = memory.buffer.byteLength / 1048576;
    console.log(
      `1M buyers: ${ms.toFixed(0)} ms, ${summary.events_processed} events, ${mib.toFixed(0)} MiB wasm memory`,
    );
    expect(summary.events_processed).toBeGreaterThan(1_000_000);
    expect(ms).toBeLessThanOrEqual(10_000 * SLACK);
    expect(mib).toBeLessThanOrEqual(2048);
  }, 120_000);
});
