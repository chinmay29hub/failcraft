import type {
  BucketSnapshot,
  DomainEvent,
  FlashSaleParams,
  FlashSaleSummary,
  RunRequest,
  RunSummary,
} from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import { COMPARE_SERIES, originLabel, seriesOf } from "../src/compare";
import { fmtCount } from "../src/format";
import { metricId, selectStats } from "../src/metrics";
import { presetRequest } from "../src/presets";
import { buildReport } from "../src/report";
import { eventRows, parseSummary, witnessGroups } from "../src/results";

const base = presetRequest("01-naive-rmw") as RunRequest;
const params = base.params as FlashSaleParams;
const sku = params.scenario.skus[0].id;
const ENDS = [2_406_377_000, 2_640_118_000, 2_710_552_000, 3_020_904_000];

/** 100 buckets of 100 ms (orders and p99 absent in the last ten) and a summary of 4 oversells. */
function fixture() {
  const ids = {
    orders: metricId("orders_confirmed_total", { sku }),
    stock: metricId("stock_true", { sku }),
    latency: metricId("latency_ns", { box: "buyers" }),
  };
  const hist = (p: number) => ({ count: 1, max_ns: p, p50_ns: p, p95_ns: p, p99_ns: p });
  const buckets = Array.from({ length: 100 }, (_, i): BucketSnapshot => {
    const live = i < 90;
    return {
      start_ns: i * 1e8,
      end_ns: (i + 1) * 1e8,
      counters: live ? { [ids.orders]: 5 } : {},
      gauges: { [ids.stock]: 500 - 5 * (i + 1) },
      histograms: live ? { [ids.latency]: hist((100 + i) * 1e6) } : {},
    };
  });
  const ev = (id: number, t_ns: number, kind: DomainEvent["kind"]): DomainEvent => ({
    id,
    t_ns,
    box: "pg",
    buyer: id,
    attempt: id,
    kind,
  });
  const sim_summary: FlashSaleSummary = {
    checks: [
      {
        id: "oversold",
        status: "fail",
        value: 4,
        witnesses: ENDS.map((_, g) => [4 * g + 1, 4 * g + 2]),
      },
      { id: "duplicate_orders", status: "pass", value: 0, witnesses: [] },
      { id: "fairness", status: "warn", value: 0.71, witnesses: [[99]] },
    ],
    witness_events: [
      ...ENDS.flatMap((t, g) => [
        ev(4 * g + 1, t - 5e6, { type: "read", sku, value: 1 }),
        ev(4 * g + 2, t, { type: "write", sku, value: 0 }),
      ]),
      ev(99, 1e9, { type: "arrive" }),
    ],
    skus: [],
    latency: hist(992e6),
  };
  const summary: RunSummary = {
    end_time_ns: 10e9,
    engine_version: "0.1.0",
    events_processed: 123_456,
    output_hash: "0".repeat(16),
    result_hash: "1".repeat(16),
    seed: base.seed,
    sim: "flashsale",
    sim_summary,
    truncated: false,
  };
  return { buckets, summary };
}

const run = fixture();
const m = buildReport({ name: "naive-checkout", preset: "01-naive-rmw", request: base, ...run });
const parsed = parseSummary(run.summary.sim_summary);

test("buildReport describes the run's request", () => {
  expect(m.facts.map((r) => r.label)).toEqual([
    "Design",
    "Preset",
    "Engine",
    "Engine version",
    "Seed",
    "Run length",
    "Events processed",
    "Result hash",
  ]);
  expect(m.facts).toContainEqual({ label: "Engine", value: "Exact (modelled)" });
  expect(m.facts).toContainEqual({ label: "Seed", value: "000000000000002a" });
  expect(m.facts).toContainEqual({ label: "Run length", value: "10.000s" });
  expect(m.facts).toContainEqual({ label: "Events processed", value: "123.4K" });
  expect(m.facts).toContainEqual({ label: "Result hash", value: "1".repeat(16) });
  expect(m.facts[1]).toEqual({ label: "Preset", value: "01-naive-rmw" });
  expect(buildReport({ name: "x", request: base, ...run }).facts[1].value).toBe("custom");
  expect(m.title).toBe("naive-checkout");
});

test("scenario rows follow the request's scenario", () => {
  const { buyers, skus } = params.scenario;
  expect(m.scenario.map((r) => r.label)).toEqual([
    "Buyers",
    "Arrival",
    "Stock",
    "Per-user limit",
    "Client timeout",
    "Client retries",
    "Payment window",
  ]);
  const row = (l: string) => m.scenario.find((r) => r.label === l)?.value;
  expect(row("Buyers")).toBe(fmtCount(buyers.count));
  expect(row("Stock")).toBe(`${skus[0].id}: ${fmtCount(skus[0].stock)}`);

  const custom = structuredClone(base);
  const p = custom.params as FlashSaleParams;
  p.scenario.buyers.arrival = { kind: "waves", window_ms: 1000, gap_ms: 2000, count: 3 };
  p.scenario.buyers.retry = { max_attempts: 1, backoff: { kind: "none" } };
  p.scenario.buyers.timeout_ms = 1500;
  p.scenario.skus = [
    { id: "a", stock: 150_400, per_user_limit: null },
    { id: "b", stock: 7 },
  ];
  p.scenario.payment_window_ms = 900_000;
  const c = buildReport({ name: "n", request: custom, ...run });
  const crow = (l: string) => c.scenario.find((r) => r.label === l)?.value;
  expect(crow("Arrival")).toBe("3 waves of 1.000s, 2.000s apart");
  expect(crow("Stock")).toBe("a: 150.4K, b: 7");
  expect(crow("Per-user limit")).toBe("none");
  expect(crow("Client timeout")).toBe("1.5s");
  expect(crow("Client retries")).toBe("none");
  expect(crow("Payment window")).toBe("900.0s");

  p.scenario.buyers.arrival = { kind: "uniform", window_ms: 10_000 };
  p.scenario.buyers.retry = {
    max_attempts: 3,
    backoff: { kind: "full_jitter", base_ms: 1, cap_ms: 2 },
  };
  p.scenario.skus = [{ id: "a", stock: 5, per_user_limit: 2 }];
  const u = buildReport({ name: "n", request: custom, ...run });
  const urow = (l: string) => u.scenario.find((r) => r.label === l)?.value;
  expect(urow("Arrival")).toBe("Uniform over 10.000s");
  expect(urow("Client retries")).toBe("full jitter ×3");
  expect(urow("Per-user limit")).toBe("2");
});

test("boxes carry kind labels and static settings; links carry role labels", () => {
  expect(m.boxes).toContainEqual({
    id: "checkout",
    kind: "Checkout",
    settings: "2 × 8 threads · pool 10 per replica",
  });
  expect(m.boxes.find((b) => b.id === "pg")?.settings).toContain("stock store");
  expect(m.links).toContainEqual({ from: "checkout", to: "pg", role: "stock store" });
});

test("stats are the end-of-run stat cards", () =>
  expect(m.stats).toEqual(
    selectStats(run.buckets, run.buckets.length - 1, { params, summary: parsed }),
  ));

test("series hold one point per bucket; orders are cumulative and p99 gaps are null", () => {
  expect(m.series.map((s) => [s.id, s.label])).toEqual(COMPARE_SERIES.map((s) => [s.id, s.label]));
  const orders = m.series[0];
  expect(orders.x).toHaveLength(100);
  expect(orders.y[0]).toBe(5);
  expect(orders.y[99]).toBe(450);
  expect(m.series[2].y[89]).toBe(189);
  expect(m.series[2].y[90]).toBeNull();
  const [x, y] = seriesOf({ params, ...run }, "orders");
  expect(orders).toMatchObject({ x, y });
});

test("checks follow CHECK_ORDER with text statuses", () => {
  expect(m.checks[0]).toEqual({
    id: "oversold",
    label: "Oversold",
    status: "FAIL",
    value: "4",
    estimate: false,
    means: "More units were sold than were in stock.",
  });
  expect(m.checks.map((c) => c.id)).toEqual(["oversold", "duplicate_orders", "fairness"]);
  expect(m.checks[2]).toMatchObject({ status: "WARN", value: "71%" });
});

test("causal events hold the first witness group of each failing or warning check", () => {
  expect(m.causal[0]).toEqual({
    check: "oversold",
    title: "Why it oversold",
    groups: 4,
    rows: eventRows(witnessGroups(parsed as FlashSaleSummary, "oversold")[0], "oversold"),
  });
  expect(m.causal.map((c) => c.check)).toEqual(["oversold", "fairness"]);
});

test("an unreadable summary gives no checks and no causal events", () => {
  const bad = { ...run.summary, sim_summary: null };
  const r = buildReport({ name: "n", request: base, summary: bad, buckets: run.buckets });
  expect(r.checks).toEqual([]);
  expect(r.causal).toEqual([]);
  expect(r.stats).toEqual(
    selectStats(run.buckets, run.buckets.length - 1, { params, summary: null }),
  );
});

test("a flow request is labelled estimated and truncation is reported", () => {
  const flow = { ...base, engine: "flow" as const };
  const r = buildReport({
    name: "n",
    request: flow,
    summary: { ...run.summary, truncated: true },
    buckets: run.buckets,
  });
  expect(r.origin).toBe("Estimated (flow)");
  expect(r.truncated).toBe(true);
  expect(r.stats.every((s) => s.estimated)).toBe(true);
  expect(m.truncated).toBe(false);
});

test("a measured run is labelled by its mode, not its request's engine", () => {
  const r = buildReport({ name: "n", request: base, mode: "real", ...run });
  expect(r.origin).toBe("Measured (real)");
  expect(originLabel("exact")).toBe("Exact (modelled)");
});

test("the verdict, highlights and per-box traffic come from the run", () => {
  expect(m.verdict.fail).toBeGreaterThan(0);
  expect(m.verdict.pass + m.verdict.fail + m.verdict.warn).toBe(m.checks.length);
  expect(m.verdict.text).toMatch(/failed/);
  const labels = m.highlights.map((h) => h.label);
  expect(labels).toContain("First order confirmed");
  expect(labels).toContain("Peak p99 latency");
  expect(m.highlights.find((h) => h.label === "Peak p99 latency")?.value).toMatch(/at 9\.\d+s/);
  expect(m.eventOps.length).toBeGreaterThan(0);
});
