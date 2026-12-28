import type { BucketSnapshot, RunRequest } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  type CompareInput,
  checkRows,
  fmtDelta,
  type MetricRow,
  MODE_LABEL,
  metricRows,
  seriesOf,
} from "../src/compare";
import { metricId, metricNames } from "../src/metrics";
import { presetRequest } from "../src/presets";
import { sampleParams } from "./fixtures";
import { loadEngine, runToEnd } from "./wasm";

const input = (req: RunRequest): CompareInput => ({
  params: req.params as CompareInput["params"],
  ...runToEnd(loadEngine(), req),
});

test("preset 01 oversells and preset 04 does not, and the diff says so", () => {
  const runs = [
    input(presetRequest("01-naive-rmw") as RunRequest),
    input(presetRequest("04-conditional-update") as RunRequest),
  ];
  const oversold = metricRows(runs).find((r) => r.id === "oversold") as MetricRow;
  expect(oversold.values[0]).toBeGreaterThan(0);
  expect(oversold.values[1]).toBe(0);
  expect(oversold.delta).toEqual([null, expect.stringMatching(/^−\d/)]);
  expect(checkRows(runs).find((r) => r.id === "oversold")).toMatchObject({
    statuses: ["fail", "pass"],
    differs: true,
  });
});

test("a metric the run lacks shows a dash, never NaN", () => {
  const { summary } = runToEnd(loadEngine(), presetRequest("01-naive-rmw") as RunRequest);
  const empty = { params: sampleParams(), summary: { ...summary, sim_summary: null }, buckets: [] };
  for (const row of metricRows([empty, empty])) {
    expect(row.text).toEqual(["—", "—"]);
    expect(row.delta).toEqual([null, "—"]);
  }
});

test("fmtDelta signs counts and durations", () => {
  expect(fmtDelta(12, "count")).toBe("+12");
  expect(fmtDelta(-4, "count")).toBe("−4");
  expect(fmtDelta(0, "count")).toBe("0");
  expect(fmtDelta(1_234, "count")).toBe("+1,234");
  expect(fmtDelta(-12_000_000, "ns")).toBe("−12ms");
});

test("seriesOf gives seconds on x and cumulative orders", () => {
  const params = sampleParams();
  const orders = metricId("orders_confirmed_total", { sku: "sku-0" });
  const b = (i: number, n: number): BucketSnapshot => ({
    start_ns: i * 1e8,
    end_ns: (i + 1) * 1e8,
    counters: { [orders]: n },
    gauges: {},
    histograms: {},
  });
  const { summary } = runToEnd(loadEngine(), presetRequest("01-naive-rmw") as RunRequest);
  const r = { params, summary, buckets: [b(0, 3), b(1, 2)] };
  expect(seriesOf(r, "orders")).toEqual([
    [0.1, 0.2],
    [3, 5],
  ]);
  expect(seriesOf(r, "oversold")).toEqual([
    [0.1, 0.2],
    [null, null],
  ]);
  expect(metricRows([r, r]).find((x) => x.id === "orders")?.values).toEqual([5, 5]);
});

test("a flow run's oversold series falls back to -stock_left", () => {
  const params = sampleParams();
  const n = metricNames(params);
  const bucket = (g: Record<string, number>): BucketSnapshot => ({
    start_ns: 0,
    end_ns: 1e8,
    counters: {},
    gauges: g,
    histograms: {},
  });
  const { summary } = runToEnd(loadEngine(), presetRequest("01-naive-rmw") as RunRequest);
  const buckets = [bucket({ [n.oversold]: 0, [n.stockTrue]: -4 })];
  expect(seriesOf({ params, summary, buckets, mode: "flow" }, "oversold")[1]).toEqual([4]);
  expect(seriesOf({ params, summary, buckets }, "oversold")[1]).toEqual([0]);
});

test("MODE_LABEL names every mode's origin", () =>
  expect(MODE_LABEL).toEqual({
    exact: "exact (modelled)",
    flow: "estimated (flow)",
    real: "measured (real)",
  }));
