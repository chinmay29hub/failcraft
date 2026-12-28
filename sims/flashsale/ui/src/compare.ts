import type {
  BucketSnapshot,
  CheckId,
  CheckStatus,
  FlashSaleParams,
  RunMode,
  RunSummary,
} from "@failcraft/schema-ts";
import { fmtCount, fmtDuration } from "./format";
import { metricId, metricNames } from "./metrics";
import { CHECK_LABEL, CHECK_ORDER, parseSummary } from "./results";

export type CompareMetricId =
  | "orders"
  | "oversold"
  | "stock_left"
  | "p99"
  | "pool_wait"
  | "rejected";
export type SeriesId = "orders" | "oversold" | "p99";
export interface CompareInput {
  params: FlashSaleParams;
  summary: RunSummary;
  buckets: BucketSnapshot[];
  /** Origin; flow runs publish the oversold gauge as 0, so the series falls back to -stock. */
  mode?: RunMode;
}

export const COMPARE_METRICS: { id: CompareMetricId; label: string; unit: "count" | "ns" }[] = [
  { id: "orders", label: "Orders", unit: "count" },
  { id: "oversold", label: "Oversold units", unit: "count" },
  { id: "stock_left", label: "Stock left", unit: "count" },
  { id: "p99", label: "p99 latency", unit: "ns" },
  { id: "pool_wait", label: "Pool wait p95 (worst bucket)", unit: "ns" },
  { id: "rejected", label: "Sold-out responses", unit: "count" },
];
export const COMPARE_SERIES: { id: SeriesId; label: string }[] = [
  { id: "orders", label: "Orders confirmed" },
  { id: "oversold", label: "Oversold units" },
  { id: "p99", label: "p99 latency (ms)" },
];
export const MODE_LABEL: Record<RunMode, string> = {
  exact: "exact (modelled)",
  flow: "estimated (flow)",
  real: "measured (real)",
};

export type OriginLabel = "Exact (modelled)" | "Estimated (flow)" | "Measured (real)";
/** `MODE_LABEL` in sentence case: the one source of the origin label (P10-8). */
export const originLabel = (m: RunMode): OriginLabel =>
  (MODE_LABEL[m][0].toUpperCase() + MODE_LABEL[m].slice(1)) as OriginLabel;

export interface MetricRow {
  id: CompareMetricId;
  label: string;
  values: (number | null)[];
  text: string[];
  delta: (string | null)[];
}
export interface CheckRow {
  id: CheckId;
  label: string;
  statuses: (CheckStatus | null)[];
  differs: boolean;
}

const DASH = "—";
const sum = (xs: number[]) => xs.reduce((a, x) => a + x, 0);

/** The run's own check value: the one oversold number every tab shows. */
const checkOf = (r: CompareInput, id: CheckId) =>
  parseSummary(r.summary.sim_summary)?.checks.find((c) => c.id === id)?.value;

export function finalMetrics(r: CompareInput): Record<CompareMetricId, number | null> {
  const n = metricNames(r.params);
  const last = r.buckets[r.buckets.length - 1];
  const waits = r.buckets.flatMap((b) =>
    n.poolBoxes.flatMap((c) => b.histograms[metricId("pool_wait_ns", { box: c })]?.p95_ns ?? []),
  );
  return {
    orders: last ? sum(r.buckets.map((b) => b.counters[n.orders] ?? 0)) : null,
    oversold: last ? (checkOf(r, "oversold") ?? last.gauges[n.oversold] ?? 0) : null,
    stock_left: last?.gauges[n.stockTrue] ?? null,
    p99: parseSummary(r.summary.sim_summary)?.latency.p99_ns ?? null,
    pool_wait: waits.length ? Math.max(...waits) : null,
    rejected: last ? sum(r.buckets.map((b) => b.counters[n.soldOut] ?? 0)) : null,
  };
}

export function fmtDelta(d: number, unit: "count" | "ns"): string {
  if (d === 0) return "0";
  const a = Math.abs(d);
  return (d < 0 ? "−" : "+") + (unit === "count" ? fmtCount(a) : fmtDuration(a));
}

export function metricRows(runs: CompareInput[]): MetricRow[] {
  const all = runs.map(finalMetrics);
  return COMPARE_METRICS.map(({ id, label, unit }) => {
    const values = all.map((m) => m[id]);
    const base = values[0];
    return {
      id,
      label,
      values,
      text: values.map((v) =>
        v === null ? DASH : unit === "count" ? fmtCount(v) : fmtDuration(v),
      ),
      delta: values.map((v, j) =>
        j === 0 ? null : v === null || base === null ? DASH : fmtDelta(v - base, unit),
      ),
    };
  });
}

export function checkRows(runs: CompareInput[]): CheckRow[] {
  const sums = runs.map((r) => parseSummary(r.summary.sim_summary));
  return CHECK_ORDER.map((id) => {
    const statuses = sums.map((s) => s?.checks.find((c) => c.id === id)?.status ?? null);
    return {
      id,
      label: CHECK_LABEL[id],
      statuses,
      differs: statuses.some((s) => s !== statuses[0]),
    };
  });
}

export function seriesOf(r: CompareInput, id: SeriesId): [number[], (number | null)[]] {
  const n = metricNames(r.params);
  let total = 0;
  const ys = r.buckets.map((b): number | null => {
    if (id === "orders") {
      total += b.counters[n.orders] ?? 0;
      return total;
    }
    if (id === "oversold") {
      const g = b.gauges[n.oversold] ?? null;
      const left = b.gauges[n.stockTrue];
      return r.mode === "flow" && left !== undefined ? Math.max(g ?? 0, -left) : g;
    }
    const p99 = b.histograms[n.latency]?.p99_ns;
    return p99 === undefined ? null : p99 / 1e6;
  });
  return [r.buckets.map((b) => b.end_ns / 1e9), ys];
}
