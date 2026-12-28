import type { BucketSnapshot, FlashSaleParams } from "@failcraft/schema-ts";
import { metricId } from "@failcraft/sim-flashsale-ui";

const K8S = new Set([
  "deployment",
  "cluster",
  "autoscaler",
  "probes",
  "gateway",
  "service_mesh",
  "chaos",
]);

export const hasK8s = (p: FlashSaleParams) => p.design.boxes.some((b) => K8S.has(b.kind));

export interface ClusterPoint {
  t_ns: number;
  ready: number | null;
  desired: number | null;
  queue: number;
  /** Null when the bucket saw no latency samples. */
  p99_ns: number | null;
  /** Pod restarts in this bucket; null without a deployment. */
  restarts: number | null;
  /** Buyer requests that ended error, timeout, throttled, blocked or limit_exceeded; null if never published. */
  rejected: number | null;
}

const REJECTED = ["error", "timeout", "throttled", "blocked", "limit_exceeded"];

/**
 * One point per bucket from metrics the engine publishes: pods{state=ready}, pods_desired,
 * queue_depth (summed over boxes), restarts_total per bucket, the buyers' rejected outcomes and
 * latency p99. In-flight requests are only published for queue boxes, so they are not charted.
 */
export function clusterSeries(p: FlashSaleParams, buckets: BucketSnapshot[]): ClusterPoint[] {
  const deps = p.design.boxes.filter((b) => b.kind === "deployment").map((b) => b.id);
  const buyers = p.design.boxes.find((b) => b.kind === "buyers")?.id ?? "";
  const lat = metricId("latency_ns", { box: buyers });
  return buckets.map((b) => {
    const sum = (name: string, labels?: Record<string, string>) =>
      deps.reduce((a, box) => a + (b.gauges[metricId(name, { box, ...labels })] ?? 0), 0);
    const h = b.histograms[lat];
    const keys = REJECTED.map((o) => metricId("requests_total", { box: buyers, outcome: o }));
    const published = keys.filter((k) => k in b.counters);
    return {
      t_ns: b.start_ns,
      ready: deps.length ? sum("pods", { state: "ready" }) : null,
      desired: deps.length ? sum("pods_desired") : null,
      queue: Object.entries(b.gauges).reduce(
        (a, [k, v]) => (k.startsWith("queue_depth{") ? a + v : a),
        0,
      ),
      p99_ns: h && h.count > 0 ? h.p99_ns : null,
      restarts: deps.length
        ? deps.reduce((a, box) => a + (b.counters[metricId("restarts_total", { box })] ?? 0), 0)
        : null,
      rejected: published.length ? published.reduce((a, k) => a + b.counters[k], 0) : null,
    };
  });
}

export interface ClusterCaptions {
  peakP99?: { ms: number; t_ns: number };
  minReady?: { n: number; of: number; t_ns: number };
}

export function clusterCaptions(pts: ClusterPoint[]): ClusterCaptions {
  const out: ClusterCaptions = {};
  for (const p of pts) {
    if (p.p99_ns !== null && (!out.peakP99 || p.p99_ns / 1e6 > out.peakP99.ms))
      out.peakP99 = { ms: p.p99_ns / 1e6, t_ns: p.t_ns };
    if (p.ready !== null && (!out.minReady || p.ready < out.minReady.n))
      out.minReady = { n: p.ready, of: 0, t_ns: p.t_ns };
  }
  if (out.minReady) out.minReady.of = Math.max(...pts.map((p) => p.desired ?? 0), out.minReady.n);
  return out;
}

export const INCIDENT_NOTE =
  "Checks cover correctness only; look at the Cluster chart for the incident.";
export const isIncidentPreset = (preset?: string) => /^1[1-7]-k8s-/.test(preset ?? "");
