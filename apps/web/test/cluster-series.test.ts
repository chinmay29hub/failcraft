import type { BucketSnapshot, FlashSaleParams } from "@failcraft/schema-ts";
import { metricId } from "@failcraft/sim-flashsale-ui";
import { expect, test } from "vitest";
import {
  clusterCaptions,
  clusterSeries,
  hasK8s,
  isIncidentPreset,
} from "@/components/workspace/results/cluster-series";
import { params } from "@/lib/workspace/load";
import { presetDoc } from "./fixtures";

const doc = presetDoc("11-k8s-hpa-spike");
const p = params(doc) as FlashSaleParams;
const dep = p.design.boxes.find((b) => b.kind === "deployment")?.id ?? "";
const buyers = p.design.boxes.find((b) => b.kind === "buyers")?.id ?? "";

const bucket = (i: number, ready: number, p99ms: number): BucketSnapshot =>
  ({
    start_ns: i * 1e8,
    end_ns: (i + 1) * 1e8,
    counters: {},
    gauges: {
      [metricId("pods", { box: dep, state: "ready" })]: ready,
      [metricId("pods_desired", { box: dep })]: 4,
      [metricId("queue_depth", { box: "x" })]: i,
    },
    histograms: p99ms
      ? {
          [metricId("latency_ns", { box: buyers })]: {
            count: 5,
            max_ns: 0,
            p50_ns: 0,
            p95_ns: 0,
            p99_ns: p99ms * 1e6,
          },
        }
      : {},
  }) as BucketSnapshot;

test("incident shows as peak p99 and min ready pods while checks pass", () => {
  const pts = clusterSeries(p, [bucket(0, 4, 8), bucket(1, 1, 0), bucket(2, 2, 900)]);
  expect(hasK8s(p)).toBe(true);
  expect(pts.map((x) => x.queue)).toEqual([0, 1, 2]);
  expect(pts[1].p99_ns).toBeNull();
  expect(clusterCaptions(pts)).toEqual({
    peakP99: { ms: 900, t_ns: 2e8 },
    minReady: { n: 1, of: 4, t_ns: 1e8 },
  });
  expect(isIncidentPreset("13-k8s-sidecar-limit")).toBe(true);
  expect(isIncidentPreset("01-naive-rmw")).toBe(false);
});

test("restarts and rejected requests are per-bucket sums; absent series are null", () => {
  const b = {
    ...bucket(0, 4, 0),
    counters: {
      [metricId("restarts_total", { box: dep })]: 2,
      [metricId("requests_total", { box: buyers, outcome: "timeout" })]: 3,
      [metricId("requests_total", { box: buyers, outcome: "throttled" })]: 4,
      [metricId("requests_total", { box: buyers, outcome: "sold_out" })]: 99,
    },
  } as BucketSnapshot;
  const [pt] = clusterSeries(p, [b]);
  expect([pt.restarts, pt.rejected]).toEqual([2, 7]);
  expect(clusterSeries(p, [bucket(0, 4, 0)])[0].rejected).toBeNull();
});
