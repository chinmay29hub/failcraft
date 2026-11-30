import type {
  BoxSpec,
  BucketSnapshot,
  FlashSaleParams,
  FlashSaleSummary,
  Role,
} from "@failcraft/schema-ts";
import { STRATEGY_LABEL } from "./capabilities";
import { fmtCount, fmtDuration, fmtSeconds } from "./format";
import { firstViolationNs } from "./results";
import { ROLE_LABEL } from "./roles";

// The only file that knows metric names (C7). Counters and histograms appear in a bucket only
// when touched; gauges carry over.

/** `name{k="v",...}` with labels sorted by key; mirrors `metric_id` in engine/core/src/metrics.rs. */
export function metricId(name: string, labels?: Record<string, string>): string {
  const keys = Object.keys(labels ?? {}).sort();
  if (!labels || keys.length === 0) return name;
  return `${name}{${keys.map((k) => `${k}="${labels[k]}"`).join(",")}}`;
}

export const TARGETS = { latencyP99Ms: 500, poolWaitP95Ms: 100 };

/** Index of the last bucket with `start_ns <= t_ns`, or -1. Binary search: runs every frame. */
export function bucketAt(buckets: BucketSnapshot[], t_ns: number): number {
  let lo = 0;
  let hi = buckets.length; // first index with start_ns > t_ns lies in [lo, hi]
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (buckets[mid].start_ns <= t_ns) lo = mid + 1;
    else hi = mid;
  }
  return lo - 1;
}

export type Engine = "exact" | "flow";

export type StatId = "orders" | "oversold" | "stock_left" | "p99" | "pool_wait" | "rejected";
export interface Stat {
  id: StatId;
  label: string;
  value: string;
  foot: string;
  status: "none" | "ok" | "warn" | "fail";
  /** True for flow-engine numbers: the UI labels them as estimates. */
  estimated: boolean;
}

const DASH = "—";
const idsOf = (p: FlashSaleParams, kind: BoxSpec["kind"]) =>
  p.design.boxes.filter((b) => b.kind === kind).map((b) => b.id);

/** Every metric id a run of these params reads (first SKU, first buyers box). */
export function metricNames(p: FlashSaleParams) {
  const sku = p.scenario.skus[0]?.id ?? "";
  const buyers = idsOf(p, "buyers")[0];
  return {
    sku,
    buyers,
    checkouts: idsOf(p, "checkout"),
    orders: metricId("orders_confirmed_total", { sku }),
    oversold: metricId("oversold_units", { sku }),
    stockTrue: metricId("stock_true", { sku }),
    latency: metricId("latency_ns", { box: buyers }),
    soldOut: metricId("requests_total", { box: buyers, outcome: "sold_out" }),
  };
}

export function selectStats(
  buckets: BucketSnapshot[],
  i: number,
  ctx: { params: FlashSaleParams; summary: FlashSaleSummary | null; engine?: Engine },
): Stat[] {
  const n = metricNames(ctx.params);
  const sku = ctx.params.scenario.skus[0];
  // No sku (the load path rejects that): every card stays "—" rather than throwing in render.
  const cur = sku && i >= 0 ? buckets[i] : undefined;
  const sum = (id: string) =>
    buckets.slice(0, i + 1).reduce((a, x) => a + (x.counters[id] ?? 0), 0);
  const estimated = ctx.engine === "flow";
  const stat = (
    s: Omit<Stat, "value" | "status" | "estimated"> & { value?: string; status?: Stat["status"] },
  ): Stat => ({
    value: DASH,
    status: "none",
    estimated,
    ...s,
  });
  const first = ctx.summary ? firstViolationNs(ctx.summary, "oversold") : null;
  const oversold = cur ? (cur.gauges[n.oversold] ?? 0) : 0;
  const left = cur?.gauges[n.stockTrue];
  const p99 = cur?.histograms[n.latency]?.p99_ns;
  const waits = cur
    ? n.checkouts.flatMap((c) => cur.histograms[metricId("pool_wait_ns", { box: c })]?.p95_ns ?? [])
    : [];
  const wait = waits.length ? Math.max(...waits) : undefined;
  return [
    stat({
      id: "orders",
      label: "Orders",
      foot: sku ? `for ${fmtCount(sku.stock)} units` : DASH,
      ...(cur && { value: fmtCount(sum(n.orders)), status: "ok" }),
    }),
    stat({
      id: "oversold",
      label: "Oversold",
      foot:
        cur && first !== null && first <= cur.end_ns
          ? `first at ${fmtSeconds(first, 3)}`
          : "none so far",
      ...(cur && { value: fmtCount(oversold), status: oversold > 0 ? "fail" : "ok" }),
    }),
    stat({
      id: "stock_left",
      label: "Stock left",
      foot: "should never go below 0",
      ...(left !== undefined && { value: fmtCount(left), status: left < 0 ? "fail" : "ok" }),
    }),
    stat({
      id: "p99",
      label: "p99 latency",
      foot: `target ${TARGETS.latencyP99Ms}ms`,
      ...(p99 !== undefined && {
        value: fmtDuration(p99),
        status: p99 > TARGETS.latencyP99Ms * 1e6 ? "warn" : "ok",
      }),
    }),
    stat({
      id: "pool_wait",
      label: "Pool wait p95",
      foot: `target ${TARGETS.poolWaitP95Ms}ms`,
      ...(wait !== undefined && {
        value: fmtDuration(wait),
        status: wait > TARGETS.poolWaitP95Ms * 1e6 ? "warn" : "ok",
      }),
    }),
    stat({
      id: "rejected",
      label: "Rejected",
      foot: '"sold out" responses',
      ...(cur && { value: fmtCount(sum(n.soldOut)), status: "ok" }),
    }),
  ];
}

/** Every metric id the selectors read. */
export function metricIdsFor(p: FlashSaleParams): {
  counters: string[];
  gauges: string[];
  histograms: string[];
} {
  const n = metricNames(p);
  const by = (kind: BoxSpec["kind"], name: string) =>
    idsOf(p, kind).map((box) => metricId(name, { box }));
  return {
    counters: [
      n.orders,
      n.soldOut,
      ...idsOf(p, "load_balancer").map((box) =>
        metricId("requests_total", { box, outcome: "forwarded" }),
      ),
      ...by("postgres", "lock_waits_total"),
    ],
    gauges: [
      n.oversold,
      n.stockTrue,
      ...by("checkout", "queue_depth"),
      ...by("postgres", "db_connections"),
    ],
    histograms: [n.latency, ...by("checkout", "pool_wait_ns")],
  };
}

export type Tone = "default" | "warn" | "fail";
export interface Line {
  text: string;
  tone: Tone;
}
const line = (text: string, tone: Tone = "default"): Line => ({ text, tone });

const LB_LABEL: Record<string, string> = {
  round_robin: "round robin",
  least_conn: "least-conn",
  p2c: "power of two",
};

export function nodeLines(
  box: BoxSpec,
  ctx: {
    params: FlashSaleParams;
    bucket?: BucketSnapshot;
    hot: boolean;
    incomingRoles: Role[];
    engine?: Engine;
  },
): Line[] {
  const { bucket, incomingRoles } = ctx;
  const approx = ctx.engine === "flow" ? "≈ " : "";
  const gauge = (name: string) => bucket?.gauges[metricId(name, { box: box.id })] ?? 0;
  const counter = (name: string) => bucket?.counters[metricId(name, { box: box.id })] ?? 0;
  switch (box.kind) {
    case "buyers": {
      const { count, arrival, retry } = ctx.params.scenario.buyers;
      return [
        line(`${fmtCount(count)} · ${arrival.kind}`),
        line(
          retry.max_attempts <= 1
            ? "retry: none"
            : `retry: ${retry.backoff.kind.replaceAll("_", " ")} ×${retry.max_attempts}`,
        ),
      ];
    }
    case "load_balancer": {
      const out = [line(LB_LABEL[box.algorithm] ?? box.algorithm)];
      if (bucket) {
        const prefix = `requests_total{box="${box.id}",`;
        const total = Object.entries(bucket.counters).reduce(
          (a, [k, v]) => (k.startsWith(prefix) ? a + v : a),
          0,
        );
        out.push(
          line(`${approx}${fmtCount((total * 1e9) / (bucket.end_ns - bucket.start_ns))} req/s`),
        );
      }
      return out;
    }
    case "checkout": {
      const out = [
        line(`${box.replicas} × ${box.threads_per_replica} threads`),
        line(`pool ${box.pool_size} per replica`),
      ];
      const q = gauge("queue_depth");
      if (q > 0) out.push(line(`${approx}${fmtCount(q)} queued`, "warn"));
      return out;
    }
    case "postgres": {
      const out: Line[] = [];
      if (incomingRoles.includes("stock_store")) out.push(line(ROLE_LABEL.stock_store));
      if (bucket) {
        const c = gauge("db_connections");
        out.push(
          line(
            `${approx}connections ${c}/${box.max_connections}`,
            c >= box.max_connections ? "warn" : "default",
          ),
        );
        const w = counter("lock_waits_total");
        if (w > 0)
          out.push(line(`${approx}${fmtCount(w)} lock waits`, ctx.hot ? "fail" : "default"));
      }
      out.push(line(STRATEGY_LABEL[box.strategy.kind] ?? box.strategy.kind));
      return out;
    }
    case "payment": {
      const out = [
        line(`fail ${Number((box.fail_prob * 100).toFixed(2))}% · timeout ${box.timeout_ms}ms`),
      ];
      if (incomingRoles.includes("payment_provider")) out.push(line(ROLE_LABEL.payment_provider));
      return out;
    }
    default: {
      const never: never = box;
      return never;
    }
  }
}
