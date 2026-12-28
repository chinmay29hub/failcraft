import type { FlashSaleParams, RunRequest, RunSummary } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import { STORE_CAPABILITIES } from "../src/capabilities";
import { presetRequest } from "../src/presets";
import {
  applyField,
  fmtAxisValue,
  fmtMetric,
  intMax,
  pointMetrics,
  SWEEP_METRICS,
  type SweepField,
  sweepFields,
} from "../src/sweep";

const base = presetRequest("01-naive-rmw") as RunRequest;
const byId = (id: string) => sweepFields(base).find((x) => x.id === id) as SweepField;

test("sweepFields lists numeric, enum and union fields of every box and the scenario", () => {
  const ids = sweepFields(base).map((f) => f.id);
  expect(ids).toEqual(
    expect.arrayContaining([
      "box:lb:algorithm",
      "box:checkout:replicas",
      "box:checkout:pool_size",
      "box:checkout:idempotency",
      "box:checkout:retry.max_attempts",
      "box:checkout:retry.backoff",
      "box:pg:isolation",
      "box:pg:strategy",
      "box:pay:fail_prob",
      "scenario:buyers.count",
      "scenario:buyers.arrival",
      "scenario:skus.0.stock",
    ]),
  );
  expect(ids).not.toEqual(expect.arrayContaining(["box:checkout:app_time"]));
  expect(ids.filter((i) => /strategy\.|backoff\.|skus\.0\.id/.test(i))).toEqual([]);
});

test("field shapes carry labels, bounds, options and the current value", () => {
  const f = Object.fromEntries(sweepFields(base).map((x) => [x.id, x]));
  expect(f["box:checkout:replicas"]).toMatchObject({
    type: "int",
    label: "checkout · Replicas",
    group: "checkout",
    current: 2,
    min: 0,
    path: ["params", "design", "boxes", 2, "replicas"],
  });
  expect(f["box:pg:isolation"].options?.map((o) => o.label)).toEqual([
    "Read committed",
    "Repeatable",
    "Serializable",
  ]);
  expect(f["box:pg:strategy"]).toMatchObject({ type: "enum", union: true, current: "naive_rmw" });
  expect(f["box:pg:strategy"].options?.map((o) => o.value)).toEqual([
    "naive_rmw",
    "select_for_update",
    "optimistic",
    "conditional_update",
    "group_commit",
    "row_per_unit",
    "bucketed",
    "advisory_lock",
  ]);
  expect(f["box:checkout:idempotency"]).toMatchObject({
    type: "enum",
    current: true,
    options: [
      { value: false, label: "Off" },
      { value: true, label: "On" },
    ],
  });
  expect(f["box:pay:fail_prob"]).toMatchObject({ type: "float", current: 0.02 });
  expect(f["scenario:skus.0.stock"].path).toEqual(["params", "scenario", "skus", 0, "stock"]);
  expect(f["scenario:buyers.count"]).toMatchObject({
    label: "Scenario · Buyers",
    group: "Scenario",
    max: 4_294_967_295,
  });
});

test("enum options follow the store's capabilities (P10-17)", () => {
  const saved = STORE_CAPABILITIES.postgres;
  STORE_CAPABILITIES.postgres = {
    strategies: ["naive_rmw", "conditional_update"],
    isolations: ["serializable"],
  };
  try {
    expect(byId("box:pg:strategy").options?.map((o) => o.value)).toEqual([
      "naive_rmw",
      "conditional_update",
    ]);
    expect(byId("box:pg:isolation").options?.map((o) => o.value)).toEqual(["serializable"]);
  } finally {
    STORE_CAPABILITIES.postgres = saved;
  }
});

test("intMax follows the integer format", () =>
  expect([intMax("uint32"), intMax("uint64"), intMax(undefined)]).toEqual([
    4_294_967_295, 9_007_199_254_740_991, 9_007_199_254_740_991,
  ]));

test("applyField sets the value at the field's path and leaves base untouched", () => {
  const r = applyField(base, byId("box:checkout:replicas"), 4);
  expect((r.params as FlashSaleParams).design.boxes[2]).toMatchObject({ replicas: 4 });
  expect((base.params as FlashSaleParams).design.boxes[2]).toMatchObject({ replicas: 2 });
});

test("applyField writes a union variant with its defaults", () => {
  const r = applyField(base, byId("box:pg:strategy"), "optimistic");
  expect((r.params as FlashSaleParams).design.boxes[3]).toMatchObject({
    strategy: { kind: "optimistic", max_retries: 3 },
  });
});

test("applyField with the current value returns a request equal to the base", () => {
  for (const f of sweepFields(base)) expect(applyField(base, f, f.current)).toEqual(base);
});

test("applyField throws when the box is gone", () => {
  const f = byId("box:checkout:replicas");
  const p = structuredClone(base.params) as FlashSaleParams;
  p.design.boxes.splice(2, 1);
  expect(() => applyField({ ...base, params: p }, f, 3)).toThrow('no box "checkout"');
});

const runSummary = (sim_summary: unknown): RunSummary => ({
  engine_version: "0.1.0",
  sim: "flashsale",
  seed: "000000000000002a",
  end_time_ns: 0,
  events_processed: 13757,
  truncated: false,
  result_hash: "0".repeat(16),
  output_hash: "0".repeat(16),
  sim_summary,
});

const check = (id: string, status: string, value: number) => ({ id, status, value, witnesses: [] });
const sku = (id: string, confirmed: number) => ({
  id,
  initial: 500,
  confirmed,
  true_remaining: 0,
  row_value: 0,
});

test("pointMetrics reads the summary", () => {
  const s = runSummary({
    checks: [
      check("oversold", "fail", 4),
      check("duplicate_orders", "pass", 0),
      check("fairness", "pass", 0.95),
    ],
    witness_events: [],
    skus: [sku("sku-0", 498), sku("sku-1", 3)],
    latency: { count: 501, p50_ns: 1e6, p95_ns: 5e7, p99_ns: 9e7, max_ns: 1e8 },
  });
  expect(pointMetrics(s)).toEqual({
    orders: 501,
    oversold: 4,
    duplicate_orders: 0,
    failing_checks: 1,
    fairness: 0.95,
    p50_ns: 1e6,
    p99_ns: 9e7,
    events: 13757,
  });
});

test("pointMetrics returns nulls except events when the summary is unreadable", () =>
  expect(pointMetrics(runSummary({}))).toEqual({
    orders: null,
    oversold: null,
    duplicate_orders: null,
    failing_checks: null,
    fairness: null,
    p50_ns: null,
    p99_ns: null,
    events: 13757,
  }));

test("SWEEP_METRICS ids, order and labels are fixed", () =>
  expect(SWEEP_METRICS).toEqual([
    { id: "orders", label: "Orders confirmed", unit: "count" },
    { id: "oversold", label: "Oversold units", unit: "count" },
    { id: "duplicate_orders", label: "Duplicate orders", unit: "count" },
    { id: "failing_checks", label: "Failing checks", unit: "count" },
    { id: "fairness", label: "Fairness", unit: "fraction" },
    { id: "p50_ns", label: "p50 latency", unit: "ns" },
    { id: "p99_ns", label: "p99 latency", unit: "ns" },
    { id: "events", label: "Events processed", unit: "count" },
  ]));

test("fmtMetric and fmtAxisValue format by unit and by option", () => {
  expect([
    fmtMetric("fairness", 0.953),
    fmtMetric("orders", null),
    fmtMetric("p99_ns", 90_000_000),
    fmtMetric("orders", 1_234),
  ]).toEqual(["95%", "—", "90ms", "1,234"]);
  expect(fmtAxisValue(byId("box:pg:strategy"), "optimistic")).toBe("Optimistic version + retries");
  expect(fmtAxisValue(byId("box:checkout:idempotency"), false)).toBe("Off");
  // P10-10: exact integers, never fmtCount's "150K".
  expect(fmtAxisValue(byId("scenario:buyers.count"), 150_400)).toBe("150,400");
  expect(fmtAxisValue(byId("box:pay:fail_prob"), 0.05)).toBe("0.05");
});

test("the strategy axis does not offer redis_lock without a lock backend", () => {
  expect(byId("box:pg:strategy").options?.map((o) => o.value)).not.toContain("redis_lock");
});
