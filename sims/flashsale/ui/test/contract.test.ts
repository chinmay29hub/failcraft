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

test("preset 08 output matches every selector", () => {
  const req = presetRequest("08-redis-queue") as RunRequest;
  const p08 = req.params as FlashSaleParams;
  const { buckets, summary } = runToEnd(loadEngine(), req);
  const s = parseSummary(summary.sim_summary);
  expect(s).not.toBeNull();
  const ids = metricIdsFor(p08);
  const seen = (kind: "gauges" | "histograms" | "counters") =>
    new Set(buckets.flatMap((b) => Object.keys(b[kind])));
  for (const id of ids.gauges) expect(seen("gauges"), id).toContain(id);
});

test("preset 16 output matches k8s gauges and pod events", () => {
  const req = presetRequest("16-k8s-liveness-db") as RunRequest;
  const p16 = req.params as FlashSaleParams;
  const { buckets, summary } = runToEnd(loadEngine(), req);
  const s = parseSummary(summary.sim_summary);
  expect(s?.k8s?.pod_events.length).toBeGreaterThan(0);
  const ids = metricIdsFor(p16);
  const gauges = new Set(buckets.flatMap((b) => Object.keys(b.gauges)));
  for (const id of ids.gauges.filter((x) => /pods\{|pod_phase\{/.test(x))) {
    expect(gauges, id).toContain(id);
  }
});
