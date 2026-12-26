import type { BoxSpec, BucketSnapshot, FlashSaleSummary, Role } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  bucketAt,
  metricId,
  metricIdsFor,
  metricNames,
  nodeLines,
  type Stat,
  selectStats,
} from "../src/metrics";
import { PRESETS } from "../src/presets";
import { sampleParams } from "./fixtures";

const params = sampleParams();
const box = (id: string): BoxSpec => {
  const b = params.design.boxes.find((x) => x.id === id);
  if (!b) throw new Error(id);
  return b;
};
const SEC = 1e9;
const bucket = (i: number, p: Partial<BucketSnapshot> = {}): BucketSnapshot => ({
  start_ns: i * SEC,
  end_ns: (i + 1) * SEC,
  counters: {},
  gauges: {},
  histograms: {},
  ...p,
});
const hist = (p99_ns: number, p95_ns = p99_ns) => ({
  count: 1,
  max_ns: p99_ns,
  p50_ns: 0,
  p95_ns,
  p99_ns,
});
const ORDERS = 'orders_confirmed_total{sku="sku-0"}';
const b = [
  bucket(0, { counters: { [ORDERS]: 200 } }),
  bucket(1, { counters: { [ORDERS]: 250, 'requests_total{box="buyers",outcome="sold_out"}': 7 } }),
  bucket(2, {
    counters: { [ORDERS]: 54 },
    gauges: { 'oversold_units{sku="sku-0"}': 4, 'stock_true{sku="sku-0"}': -4 },
    histograms: {
      'latency_ns{box="buyers"}': hist(840e6),
      'pool_wait_ns{box="checkout"}': hist(0, 120e6),
    },
  }),
];
const summary: FlashSaleSummary = {
  checks: [{ id: "oversold", status: "fail", value: 4, witnesses: [[1]] }],
  witness_events: [
    { id: 1, t_ns: 2_406_000_000, box: "pg", buyer: 1, attempt: 0, kind: { type: "commit" } },
  ],
  skus: [],
  latency: hist(0),
};
const ctx = { params, summary };
const stat = (s: Stat[], id: string) => {
  const x = s.find((y) => y.id === id);
  if (!x) throw new Error(id);
  return x;
};

test("metricId sorts labels and omits braces without labels", () => {
  expect(metricId("requests_total", { outcome: "sold_out", box: "buyers" })).toBe(
    'requests_total{box="buyers",outcome="sold_out"}',
  );
  expect(metricId("x")).toBe("x");
});

test("bucketAt finds the last bucket starting at or before t", () => {
  expect([bucketAt(b, -1), bucketAt(b, 0), bucketAt(b, 1.5 * SEC), bucketAt(b, 9 * SEC)]).toEqual([
    -1, 0, 1, 2,
  ]);
  expect(bucketAt([], 5)).toBe(-1);
});

test("bucketAt is exact at every boundary of a long run", () => {
  const many = Array.from({ length: 10_000 }, (_, i) => bucket(i));
  for (const i of [0, 1, 4_999, 5_000, 9_998, 9_999]) {
    expect(bucketAt(many, i * SEC)).toBe(i);
    expect(bucketAt(many, i * SEC - 1)).toBe(i - 1);
  }
  expect(bucketAt(many, 1e15)).toBe(9_999);
  expect(bucketAt([bucket(0)], 0)).toBe(0);
});

test("selectStats shows dashes instead of throwing when the scenario has no sku", () => {
  const empty = { ...params, scenario: { ...params.scenario, skus: [] } };
  const stats = selectStats(b, 2, { params: empty, summary: null });
  expect(stats.map((s) => [s.value, s.status])).toEqual(stats.map(() => ["—", "none"]));
  expect(stat(stats, "orders").foot).toBe("—");
});

test("selectStats sums counters up to the playhead", () => {
  expect(stat(selectStats(b, 1, ctx), "orders").value).toBe("450");
  expect(stat(selectStats(b, 2, ctx), "orders")).toMatchObject({
    value: "504",
    foot: "of 500 in stock",
    status: "ok",
  });
  expect(stat(selectStats(b, 2, ctx), "rejected").value).toBe("7");
});

test("selectStats reads gauges at the playhead and flags failures", () => {
  expect(stat(selectStats(b, 2, ctx), "oversold")).toMatchObject({
    value: "4",
    status: "fail",
    foot: "first at 2.406s",
  });
  expect(stat(selectStats(b, 2, ctx), "stock_left")).toMatchObject({ value: "−4", status: "fail" });
  expect(stat(selectStats(b, 0, ctx), "oversold")).toMatchObject({
    value: "0",
    foot: "none so far",
    status: "ok",
  });
});

test("p99 warns above the target and pool wait takes the worst checkout", () => {
  const p = sampleParams();
  p.design.boxes.push({ ...(box("checkout") as object), id: "checkout-2" } as BoxSpec);
  const s = selectStats(
    [
      bucket(0, {
        histograms: {
          'latency_ns{box="buyers"}': hist(840e6),
          'pool_wait_ns{box="checkout"}': hist(0, 120e6),
          'pool_wait_ns{box="checkout-2"}': hist(0, 210e6),
        },
      }),
    ],
    0,
    { params: p, summary: null },
  );
  expect(stat(s, "p99")).toMatchObject({ value: "840ms", status: "warn", foot: "target 500ms" });
  expect(stat(s, "pool_wait")).toMatchObject({ value: "210ms", status: "warn" });
  expect(stat(selectStats(b, 0, ctx), "p99")).toMatchObject({ value: "—", status: "none" });
});

test("stats before the first bucket show a dash", () =>
  expect(selectStats([], -1, ctx).every((x) => x.value === "—" && x.status === "none")).toBe(true));

test("selectStats returns the six stats in mockup order", () =>
  expect(selectStats(b, 0, ctx).map((x) => x.id)).toEqual([
    "orders",
    "oversold",
    "stock_left",
    "p99",
    "pool_wait",
    "rejected",
  ]));

test("metricIdsFor lists the ids the selectors read", () => {
  const ids = metricIdsFor(params);
  expect(ids.counters).toContain(ORDERS);
  expect(ids.gauges).toContain('stock_true{sku="sku-0"}');
  expect(ids.histograms).toContain('pool_wait_ns{box="checkout"}');
});

const c = { params, hot: false, incomingRoles: [] as Role[] };
test("nodeLines shows live load and saturation", () => {
  const lbBucket = bucket(0, {
    start_ns: 0,
    end_ns: 1e8,
    counters: { 'requests_total{box="lb",outcome="forwarded"}': 181 },
  });
  expect(nodeLines(box("lb"), { ...c, bucket: lbBucket })).toContainEqual({
    text: "1,810 req/s",
    tone: "default",
  });
  const saturated = bucket(0, {
    gauges: { 'db_connections{box="pg"}': 100 },
    counters: { 'lock_waits_total{box="pg"}': 340 },
  });
  expect(nodeLines(box("pg"), { ...c, bucket: saturated, hot: true })).toEqual(
    expect.arrayContaining([
      { text: "connections 100/100", tone: "warn" },
      { text: "340 lock waits", tone: "fail" },
    ]),
  );
});

test("nodeLines describes static config", () => {
  expect(nodeLines(box("buyers"), c)).toEqual([
    { text: "2,000 · spike", tone: "default" },
    { text: "retry: full jitter ×3", tone: "default" },
  ]);
  expect(nodeLines(box("lb"), c)).toEqual([{ text: "round robin", tone: "default" }]);
  expect(nodeLines(box("checkout"), c).map((l) => l.text)).toEqual([
    "2 × 8 threads",
    "pool 10 per replica",
  ]);
  expect(
    nodeLines(box("checkout"), {
      ...c,
      bucket: bucket(0, { gauges: { 'queue_depth{box="checkout"}': 9 } }),
    }),
  ).toContainEqual({ text: "9 queued", tone: "warn" });
  expect(nodeLines(box("pg"), { ...c, incomingRoles: ["stock_store"] }).map((l) => l.text)).toEqual(
    ["stock store", "Optimistic version + retries"],
  );
  expect(
    nodeLines(box("pay"), { ...c, incomingRoles: ["payment_provider"] }).map((l) => l.text),
  ).toEqual(["fail 2% · timeout 2000ms", "payment provider"]);
  const noRetry = sampleParams();
  noRetry.scenario.buyers.retry.max_attempts = 1;
  expect(nodeLines(box("buyers"), { ...c, params: noRetry })[1].text).toBe("retry: none");
});

test("estimated stats and checks are marked", () => {
  const flow = selectStats(b, 2, { ...ctx, engine: "flow" });
  expect(flow.every((x) => x.estimated)).toBe(true);
  expect(selectStats(b, 2, { ...ctx, engine: "exact" }).some((x) => x.estimated)).toBe(false);
  expect(selectStats(b, 2, ctx).some((x) => x.estimated)).toBe(false);
  const live = bucket(0, {
    gauges: { 'db_connections{box="pg"}': 100 },
    counters: { 'lock_waits_total{box="pg"}': 340 },
  });
  const text = (engine: "exact" | "flow") =>
    nodeLines(box("pg"), { ...c, engine, bucket: live }).map((l) => l.text);
  expect(text("flow")).toEqual([
    "≈ connections 100/100",
    "≈ 340 lock waits",
    "Optimistic version + retries",
  ]);
  expect(text("exact")).toEqual([
    "connections 100/100",
    "340 lock waits",
    "Optimistic version + retries",
  ]);
});

test("nodeLines covers chaos active and inactive states", () => {
  const p16 = PRESETS.find((p) => p.id === "16-k8s-liveness-db");
  if (!p16) throw new Error("missing preset 16-k8s-liveness-db");
  const chaos = p16.design.boxes.find((b) => b.kind === "chaos");
  if (!chaos) throw new Error("missing chaos box");
  const p16Ctx = {
    params: { design: p16.design, scenario: params.scenario },
    hot: false,
    incomingRoles: [] as Role[],
  };
  expect(nodeLines(chaos, p16Ctx)).toEqual([
    { text: "latency +2.0s → stock store @20s for 40s", tone: "default" },
  ]);
  expect(
    nodeLines(chaos, {
      ...p16Ctx,
      bucket: bucket(0, { gauges: { 'chaos_active{box="chaos-1"}': 1 } }),
    }).at(-1),
  ).toEqual({ text: "ACTIVE", tone: "fail" });
});

test("selectStats carries the last p99 back to a bucket with no samples", () => {
  const n = metricNames(params);
  const b = (start_ns: number, histograms: BucketSnapshot["histograms"]) =>
    ({ start_ns, end_ns: start_ns + 1, counters: {}, gauges: {}, histograms }) as BucketSnapshot;
  const h = { p99_ns: 5e9, p95_ns: 0, p50_ns: 0, count: 1, sum_ns: 0 } as never;
  const stats = selectStats([b(0, { [n.latency]: h }), b(1, {})], 1, { params, summary: null });
  expect(stats.find((s) => s.id === "p99")).toMatchObject({ value: "5.0s", status: "warn" });
});
