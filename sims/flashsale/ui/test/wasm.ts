import { readFileSync } from "node:fs";
import * as engine from "@failcraft/engine-wasm";
import type { BucketSnapshot, RunRequest, RunSummary, RunUpdate } from "@failcraft/schema-ts";

export type Engine = typeof engine;

let ready = false;

/** Instantiates the wasm engine once (same pattern as packages/engine-wasm/test). */
export function loadEngine(): Engine {
  if (!ready) {
    engine.initSync({
      module: readFileSync(
        new URL(
          "../../../../packages/engine-wasm/pkg/failcraft_engine_wasm_bg.wasm",
          import.meta.url,
        ),
      ),
    });
    ready = true;
  }
  return engine;
}

/** Steps a runner 100,000 events at a time until done; returns every metrics bucket and the summary. */
export function runToEnd(
  e: Engine,
  req: RunRequest,
): { buckets: BucketSnapshot[]; summary: RunSummary } {
  const r = new e.Runner(JSON.stringify(req));
  const buckets: BucketSnapshot[] = [];
  let summary: RunSummary | undefined;
  try {
    while (!r.is_done()) {
      for (const u of JSON.parse(r.step(100_000)) as RunUpdate[]) {
        if (u.type === "metrics") buckets.push(...u.buckets);
        else if (u.type === "done") summary = u.summary;
      }
    }
  } finally {
    r.free();
  }
  if (!summary) throw new Error("run finished without a done update");
  return { buckets, summary };
}
