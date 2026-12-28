import type { BoxSpec, BucketSnapshot, FlashSaleParams, Probe, Role } from "@failcraft/schema-ts";
import { STRATEGY_LABEL } from "./capabilities";
import { fmtCount, fmtDuration, fmtSeconds } from "./format";
import { deploymentOf } from "./groups";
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

/**
 * Latency as a warn-only check (never a correctness FAIL): the six engine checks judge
 * correctness, this judges speed against the p99 target. UI-derived from the summary so
 * engine goldens/schema stay unchanged.
 */
export function latencyCheck(p99Ns: number): {
  status: "pass" | "warn";
  value: string;
  targetMs: number;
} {
  return {
    status: p99Ns > TARGETS.latencyP99Ms * 1e6 ? "warn" : "pass",
    value: fmtDuration(p99Ns),
    targetMs: TARGETS.latencyP99Ms,
  };
}

/** Index of the last bucket with `start_ns <= t_ns`, or -1. Binary search: runs every frame. */
export function bucketAt(buckets: BucketSnapshot[], t_ns: number): number {
  let lo = 0;
  let hi = buckets.length;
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

export interface PodRow {
  slot: number;
  phase: "pending" | "starting" | "not_ready" | "ready" | "terminating" | "backoff";
  cpuPct: number;
}

export const POD_PHASE: Record<number, PodRow["phase"] | null> = {
  0: null,
  1: "pending",
  2: "starting",
  3: "not_ready",
  4: "ready",
  5: "terminating",
  6: "backoff",
};

export function podRows(
  depId: string,
  bucket: BucketSnapshot | undefined,
  maxSlots: number,
): PodRow[] {
  if (!bucket) return [];
  const rows: PodRow[] = [];
  for (let slot = 0; slot < maxSlots; slot++) {
    const code = bucket.gauges[metricId("pod_phase", { box: depId, pod: String(slot) })] ?? 0;
    const phase = POD_PHASE[code] ?? null;
    if (!phase) continue;
    const cpuPct = bucket.gauges[metricId("pod_cpu_pct", { box: depId, pod: String(slot) })] ?? 0;
    rows.push({ slot, phase, cpuPct });
  }
  return rows;
}

/** Every metric id a run of these params reads (first SKU, first buyers box). */
export function metricNames(p: FlashSaleParams) {
  const sku = p.scenario.skus[0]?.id ?? "";
  const buyers = idsOf(p, "buyers")[0];
  return {
    sku,
    buyers,
    checkouts: idsOf(p, "checkout"),
    // Pool queueing is published per checkout (local pool) and per connection pooler.
    poolBoxes: [...idsOf(p, "checkout"), ...idsOf(p, "connection_pooler")],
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
  ctx: {
    params: FlashSaleParams;
    summary: import("@failcraft/schema-ts").FlashSaleSummary | null;
    engine?: Engine;
  },
): Stat[] {
  const n = metricNames(ctx.params);
  const sku = ctx.params.scenario.skus[0];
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
  const left = cur?.gauges[n.stockTrue];
  const atEnd = i >= buckets.length - 1;
  // At the end the run's own oversold check is the one truth (the gauge and the card must not disagree with it).
  // Mid-run the gauge is it; only the flow engine publishes the gauge as 0, so only it falls back to -stock.
  const check = atEnd ? ctx.summary?.checks.find((c) => c.id === "oversold") : undefined;
  const oversold = !cur
    ? 0
    : check
      ? check.value
      : estimated
        ? Math.max(cur.gauges[n.oversold] ?? 0, -(left ?? 0))
        : (cur.gauges[n.oversold] ?? 0);
  // Histograms appear only in buckets that saw samples, so look back to the latest one.
  const lastHist = (id: string) => {
    if (!cur) return;
    for (let j = Math.min(i, buckets.length - 1); j >= 0; j--) {
      const h = buckets[j].histograms[id];
      // An empty bucket's histogram reads 0; fall back to the latest one with samples.
      if (h && h.count > 0) return h;
    }
  };
  const p99 =
    // At the end: the whole-run p99, the figure Compare and Experiments show. Mid-run: the latest window's.
    ((cur && atEnd ? ctx.summary?.latency.p99_ns : undefined) || undefined) ??
    lastHist(n.latency)?.p99_ns;
  const waits = cur
    ? n.poolBoxes.flatMap((c) => lastHist(metricId("pool_wait_ns", { box: c }))?.p95_ns ?? [])
    : [];
  const wait = waits.length ? Math.max(...waits) : undefined;
  const rejected = sum(n.soldOut);
  // Buyers that got neither an order nor a "sold out": lost to timeouts, errors or drops. Informational only.
  const notServed =
    cur && atEnd && ctx.summary ? ctx.params.scenario.buyers.count - sum(n.orders) - rejected : 0;
  return [
    stat({
      id: "orders",
      label: "Orders accepted",
      foot: sku ? `of ${fmtCount(sku.stock)} in stock` : DASH,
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
      foot:
        notServed > 0
          ? `${fmtCount(notServed)} buyers never got an answer`
          : '"sold out" responses',
      ...(cur && { value: fmtCount(rejected), status: "ok" }),
    }),
  ];
}

export function deploymentSlots(p: FlashSaleParams, depId: string): number {
  const link = p.design.links.find((l) => l.from === depId && l.role === "manages");
  const workload = link ? p.design.boxes.find((b) => b.id === link.to) : undefined;
  let base = workload && "replicas" in workload ? workload.replicas : 1;
  const dep = p.design.boxes.find((b) => b.id === depId);
  const scalerLink = p.design.links.find((l) => l.to === depId && l.role === "scales");
  const scaler = scalerLink ? p.design.boxes.find((b) => b.id === scalerLink.from) : undefined;
  if (scaler?.kind === "autoscaler") base = Math.max(base, scaler.max_replicas);
  if (dep?.kind === "deployment" && dep.rollout.kind === "rolling_update") {
    if (dep.rollout.set_replicas != null) base = Math.max(base, dep.rollout.set_replicas);
    base += Math.ceil((base * dep.rollout.max_surge_pct) / 100);
  }
  return base;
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
  const storeKinds: BoxSpec["kind"][] = [
    "postgres",
    "mysql",
    "distributed_sql",
    "nosql",
    "cache_kv",
  ];
  const depPodGauges = idsOf(p, "deployment").flatMap((box) => {
    const slots = deploymentSlots(p, box);
    return [
      ...(["pending", "starting", "ready", "terminating"] as const).map((state) =>
        metricId("pods", { box, state }),
      ),
      metricId("pods_desired", { box }),
      ...Array.from({ length: slots }, (_, i) => metricId("pod_phase", { box, pod: String(i) })),
    ];
  });
  return {
    counters: [
      n.orders,
      n.soldOut,
      ...idsOf(p, "load_balancer").map((box) =>
        metricId("requests_total", { box, outcome: "forwarded" }),
      ),
      ...storeKinds.flatMap((k) => by(k, "lock_waits_total")),
      ...by("service_mesh", "mesh_overflow_total"),
      ...by("deployment", "restarts_total"),
      ...p.design.boxes
        .filter(
          (b) =>
            b.kind === "deployment" &&
            (b.rollout.kind === "canary" || b.rollout.kind === "blue_green"),
        )
        .map((b) => metricId("canary_requests_total", { box: b.id })),
    ],
    gauges: [
      n.oversold,
      n.stockTrue,
      ...by("checkout", "queue_depth"),
      ...storeKinds.flatMap((k) => by(k, "db_connections")),
      ...storeKinds.flatMap((k) => by(k, "queue_depth")),
      ...by("connection_pooler", "server_connections"),
      ...by("queue_stream", "queue_depth"),
      ...by("queue_stream", "inflight"),
      ...by("outbox_relay", "outbox_pending"),
      ...p.design.boxes
        .filter((b) => b.kind === "order_saga" && b.slots != null)
        .flatMap((b) => [
          metricId("task_queue_backlog", { box: b.id }),
          metricId("activity_slots_busy", { box: b.id }),
        ]),
      ...by("chaos", "chaos_active"),
      ...by("autoscaler", "hpa_desired"),
      ...by("autoscaler", "hpa_metric_pct"),
      ...by("autoscaler", "hpa_inert"),
      ...depPodGauges,
    ],
    histograms: [
      n.latency,
      ...by("checkout", "pool_wait_ns"),
      ...by("connection_pooler", "pool_wait_ns"),
    ],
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
  ewma: "EWMA",
  peak_ewma: "peak EWMA",
  ring_hash: "ring hash",
};

const fmtMsCompact = (ms: number): string =>
  ms >= 1000 && ms % 1000 === 0 ? `${ms / 1000}s` : `${ms}ms`;

function fmtDistShort(d: {
  kind: string;
  ns?: number;
  min_ns?: number;
  max_ns?: number;
  mean_ns?: number;
  median_ns?: number;
}): string {
  const val = d.ns ?? d.mean_ns ?? d.median_ns ?? d.max_ns ?? 0;
  return fmtDuration(val);
}

function storeLines(
  box: Extract<BoxSpec, { strategy: unknown }>,
  ctx: { bucket?: BucketSnapshot; hot: boolean; incomingRoles: Role[]; engine?: Engine },
): Line[] {
  const out: Line[] = [];
  const approx = ctx.engine === "flow" ? "≈ " : "";
  if (ctx.incomingRoles.includes("stock_store")) out.push(line(ROLE_LABEL.stock_store));
  else if (ctx.incomingRoles.includes("order_store")) out.push(line(ROLE_LABEL.order_store));
  if (box.kind === "distributed_sql")
    out.push(
      line(`${box.flavor.kind.replaceAll("_", " ")} · ${box.isolation.replaceAll("_", " ")}`),
    );
  else if (box.kind === "nosql" || box.kind === "cache_kv")
    out.push(
      line((typeof box.flavor === "string" ? box.flavor : box.flavor.kind).replaceAll("_", " ")),
    );
  if (ctx.bucket) {
    if ("max_connections" in box) {
      const c = Math.round(ctx.bucket.gauges[metricId("db_connections", { box: box.id })] ?? 0);
      out.push(
        line(
          `${approx}connections ${c}/${box.max_connections}`,
          c >= box.max_connections ? "warn" : "default",
        ),
      );
    } else {
      const q = ctx.bucket.gauges[metricId("queue_depth", { box: box.id })] ?? 0;
      if (q > 0) out.push(line(`${approx}${fmtCount(q)} queued`, "warn"));
    }
    if (box.kind === "cache_kv") {
      const c = (o: string) =>
        ctx.bucket?.counters[metricId("requests_total", { box: box.id, outcome: o })] ?? 0;
      const ops = c("reserved") + c("sold_out");
      if (ops > 0)
        out.push(
          line(
            `${approx}reserved ${fmtCount(c("reserved"))} · sold out ${fmtCount(c("sold_out"))}`,
          ),
        );
      const incr =
        ctx.bucket.counters[
          metricId("kv_ops_total", { box: box.id, cmd: "incr", outcome: "ok" })
        ] ?? 0;
      if (incr > 0) out.push(line(`${approx}${fmtCount(incr)} stock restored (INCR)`));
      const lost =
        ctx.bucket.counters[metricId("failover_lost_writes_total", { box: box.id })] ?? 0;
      if (lost > 0) out.push(line(`${approx}${fmtCount(lost)} writes lost in failover`, "fail"));
    }
    // Registered only for replicated stores (a gauge that is absent reads 0).
    const lag = ctx.bucket.gauges[metricId("replica_lag_ns", { box: box.id })] ?? 0;
    if (lag > 0) out.push(line(`${approx}replica lag ${fmtDuration(lag)}`, "warn"));
    const w = ctx.bucket.counters[metricId("lock_waits_total", { box: box.id })] ?? 0;
    if (w > 0) out.push(line(`${approx}${fmtCount(w)} lock waits`, ctx.hot ? "fail" : "default"));
  }
  out.push(line(STRATEGY_LABEL[box.strategy.kind] ?? box.strategy.kind));
  return out;
}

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
  const counter2 = (name: string, k: string, v: string) =>
    bucket?.counters[metricId(name, { box: box.id, [k]: v })] ?? 0;
  const outcome = (o: string) => counter2("requests_total", "outcome", o);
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
      const depId = deploymentOf(ctx.params.design, box.id);
      const out: Line[] = [];
      if (depId) {
        const r = bucket?.gauges[metricId("pods", { box: depId, state: "ready" })] ?? box.replicas;
        const d = bucket?.gauges[metricId("pods_desired", { box: depId })] ?? box.replicas;
        out.push(line(`Deployment · ${r}/${d} ready`));
      }
      out.push(
        line(`${box.replicas} × ${box.threads_per_replica} threads`),
        line(`pool ${box.pool_size} per replica`),
      );
      const q = gauge("queue_depth");
      if (q > 0) out.push(line(`${approx}${fmtCount(q)} queued`, "warn"));
      return out;
    }
    case "postgres":
    case "mysql":
    case "distributed_sql":
    case "nosql":
    case "cache_kv":
      return storeLines(box, ctx);
    case "connection_pooler": {
      const out = [line(`${box.flavor} · ${box.mode}`)];
      if (bucket)
        out.push(line(`${approx}${gauge("server_connections")}/${box.pool_size} servers`));
      return out;
    }
    case "queue_stream": {
      const out = [line(`${box.broker.kind.replaceAll("_", " ")}`)];
      if (bucket) {
        const d = gauge("queue_depth");
        const inf = gauge("inflight");
        out.push(line(`${approx}${fmtCount(d)} ready · ${fmtCount(inf)} inflight`));
      }
      return out;
    }
    case "worker": {
      const out = [
        line(box.replicas > 0 ? `${box.replicas} × ${box.concurrency} workers` : "no workers"),
      ];
      if (bucket)
        out.push(
          line(`${approx}pool ${box.pool_size} · ${fmtCount(counter("crashes_total"))} crashes`),
        );
      return out;
    }
    case "outbox_relay": {
      const out = [line(`${box.mode.kind} relay`)];
      if (bucket) out.push(line(`${approx}${fmtCount(gauge("outbox_pending"))} pending`));
      return out;
    }
    case "reconciler": {
      return [
        line(`every ${fmtMsCompact(box.interval_ms)}`),
        line(
          [box.repair_stock && "stock", box.repair_payments && "payments"]
            .filter(Boolean)
            .join(" + ") || "idle",
        ),
      ];
    }
    case "order_saga": {
      return [
        line(
          `${box.retry.max_attempts} ${box.retry.max_attempts === 1 ? "attempt" : "attempts"} · ${box.retry.backoff.kind}`,
        ),
        ...(bucket
          ? [
              line(`${approx}${fmtCount(counter("retries_total"))} retries`),
              line(`${approx}${fmtCount(counter("compensations_total"))} cancelled`),
            ]
          : []),
        ...(box.slots != null
          ? [
              line(
                `${box.slots} ${box.slots === 1 ? "slot" : "slots"}${bucket ? ` · ${approx}${fmtCount(gauge("task_queue_backlog"))} queued` : ""}`,
              ),
            ]
          : []),
      ];
    }
    case "reservation_expiry": {
      return [
        line(`every ${fmtMsCompact(box.interval_ms)} · batch ${box.batch}`),
        ...(bucket ? [line(`${approx}${fmtCount(counter("expired_total"))} expired`)] : []),
      ];
    }
    case "payment": {
      const out = [
        line(`fail ${Number((box.fail_prob * 100).toFixed(2))}% · timeout ${box.timeout_ms}ms`),
      ];
      if (incomingRoles.includes("payment_provider")) out.push(line(ROLE_LABEL.payment_provider));
      return out;
    }
    case "cluster": {
      const out = [line(`${box.nodes} nodes · ${box.node_cpu_millis}m each`)];
      if (bucket) {
        const pending = idsOf(ctx.params, "deployment").reduce(
          (sum, dep) =>
            sum + (bucket.gauges[metricId("pods", { box: dep, state: "pending" })] ?? 0),
          0,
        );
        if (pending > 0) out.push(line(`${fmtCount(pending)} pending`, "warn"));
      }
      return out;
    }
    case "deployment": {
      const link = ctx.params.design.links.find((l) => l.from === box.id && l.role === "manages");
      const out = [link ? line(`manages ${link.to}`) : line("manages nothing yet", "warn")];
      if (box.rollout.kind === "canary" || box.rollout.kind === "blue_green") {
        const bad = (box.rollout.error_rate ?? 0) > 0;
        out.push(line(`${box.rollout.kind} rollout${bad ? " · bad release" : ""}`));
        if (bucket) out.push(line(`${approx}${fmtCount(counter("canary_requests_total"))} on new`));
      }
      return out;
    }
    case "autoscaler": {
      const head =
        box.metric.kind === "cpu"
          ? `HPA cpu ${box.metric.target_pct}% · ${box.min_replicas}–${box.max_replicas}`
          : `KEDA lag ${box.metric.lag_threshold}/pod · ${box.min_replicas}–${box.max_replicas}`;
      const out = [line(head)];
      if (bucket && metricId("hpa_desired", { box: box.id }) in bucket.gauges) {
        out.push(line(`desired ${gauge("hpa_desired")}`));
      }
      if (gauge("hpa_inert") === 1) out.push(line("inert: no CPU request", "warn"));
      return out;
    }
    case "health_probes": {
      const entries: [string, Probe][] = [
        ["liveness", box.liveness],
        ["readiness", box.readiness],
        ["startup", box.startup],
      ];
      const out = entries
        .filter(([, pr]) => pr.enabled)
        .map(([name, pr]) =>
          line(
            `${name}: ${pr.check} ${fmtMsCompact(pr.period_ms)}/${fmtMsCompact(pr.timeout_ms)} ×${pr.failure_threshold}`,
          ),
        );
      return out.length ? out : [line("no probes")];
    }
    case "gateway":
      return [line(`timeout ${box.timeout_ms}ms · ${box.retry.retries} retries`)];
    case "service_mesh": {
      const out = [
        line(`sidecar ${box.sidecar.max_concurrency} conc · ${box.retry.retries} retries`),
      ];
      const ov = counter("mesh_overflow_total");
      if (ov > 0) out.push(line(`${approx}${fmtCount(ov)} overflow`, "warn"));
      return out;
    }
    case "chaos": {
      const target = box.target.replaceAll("_", " ");
      const at = fmtMsCompact(box.at_ms);
      const f = box.fault;
      let summary: string;
      if (f.kind === "latency") {
        summary = `latency +${fmtDistShort(f.add)} → ${target} @${at} for ${fmtMsCompact(f.duration_ms)}`;
      } else if (f.kind === "pod_kill") {
        summary = `pod kill ×${f.count} → ${target} @${at}`;
      } else if (f.kind === "partition") {
        summary = `partition → ${target} @${at} for ${fmtMsCompact(f.duration_ms)}`;
      } else {
        summary = `${f.kind} ${Math.round(f.prob * 100)}% → ${target} @${at} for ${fmtMsCompact(f.duration_ms)}`;
      }
      const out = [line(summary)];
      if (gauge("chaos_active") === 1) out.push(line("ACTIVE", "fail"));
      return out;
    }
    case "bots": {
      if (!bucket) return [];
      const prefix = `requests_total{box="${box.id}",`;
      const sent = Object.entries(bucket.counters).reduce(
        (a, [k, v]) => (k.startsWith(prefix) ? a + v : a),
        0,
      );
      return sent > 0 ? [line(`${approx}${fmtCount(sent)} requests`)] : [];
    }
    case "cdn": {
      const n = (o: string) => outcome(o);
      const total = n("hit") + n("stale") + n("miss") + n("collapsed") + n("pass");
      if (total === 0) return [];
      const out = [
        line(`${approx}hit ratio ${Math.round(((n("hit") + n("stale")) / total) * 100)}%`),
        line(`${approx}${fmtCount(counter("origin_fetches_total"))} origin fetches`),
      ];
      const q = gauge("queue_depth");
      if (q > 0) out.push(line(`${approx}${fmtCount(q)} origin queued`, "warn"));
      return out;
    }
    case "bot_filter": {
      const bots = counter2("blocked_total", "who", "bot");
      const humans = counter2("blocked_total", "who", "human");
      return bots + humans > 0
        ? [
            line(`${approx}${fmtCount(bots)} bots blocked`),
            line(`${approx}${fmtCount(outcome("pass"))} allowed`),
            ...(humans > 0 ? [line(`${approx}${fmtCount(humans)} humans blocked`, "warn")] : []),
          ]
        : outcome("pass") > 0
          ? [line(`${approx}${fmtCount(outcome("pass"))} allowed`)]
          : [];
    }
    case "rate_limiter": {
      const limited = outcome("throttled");
      const allowed = outcome("allowed") + outcome("delayed");
      if (limited + allowed === 0) return [];
      return [
        line(`${approx}${fmtCount(allowed)} allowed`),
        line(`${approx}${fmtCount(limited)} limited`, limited > 0 ? "warn" : "default"),
      ];
    }
    case "waiting_room": {
      if (!bucket) return [];
      return [
        line(`${approx}${fmtCount(gauge("queue_depth"))} queued`),
        line(`${approx}${fmtCount(counter("admitted_total"))} admitted`),
      ];
    }
    case "lottery": {
      const entered = counter("entries_total");
      if (entered === 0) return [];
      const winners =
        counter2("tokens_issued_total", "who", "human") +
        counter2("tokens_issued_total", "who", "bot");
      return [
        line(`${approx}${fmtCount(entered)} entered`),
        line(`${approx}${fmtCount(winners)} winners`),
      ];
    }
    default: {
      const never: never = box;
      return never;
    }
  }
}
