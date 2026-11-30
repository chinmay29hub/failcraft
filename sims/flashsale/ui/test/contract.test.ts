import type { FlashSaleParams, FlashSaleSummary, RunRequest } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import { metricIdsFor, parseSummary, presetRequest, witnessGroups } from "../src";
import { loadEngine, runToEnd } from "./wasm";

// The real engine produces what the UI reads (names live in metrics.ts and results.ts).
test("preset 01 output matches every selector", () => {
  const req = presetRequest("01-naive-rmw") as RunRequest;
  const params01 = req.params as FlashSaleParams;
  const { buckets, summary } = runToEnd(loadEngine(), req);
  const s = parseSummary(summary.sim_summary); // the summary schema also covers every witness event's kind
  expect(s).not.toBeNull();
  const ids = metricIdsFor(params01);
  const seen = (kind: "gauges" | "histograms" | "counters") =>
    new Set(buckets.flatMap((b) => Object.keys(b[kind])));
  for (const id of ids.gauges) expect(seen("gauges"), id).toContain(id);
  for (const id of ids.histograms) expect(seen("histograms"), id).toContain(id);
  for (const id of ids.counters.filter((x) => /orders_confirmed_total|outcome="sold_out"/.test(x)))
    expect(seen("counters"), id).toContain(id);
  expect(s?.checks.find((c) => c.id === "oversold")?.status).toBe("fail");
  expect(witnessGroups(s as FlashSaleSummary, "oversold").length).toBeGreaterThan(0);
});
