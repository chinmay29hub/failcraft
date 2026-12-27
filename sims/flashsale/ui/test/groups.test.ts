import type { BucketSnapshot, Design } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  boxDefaults,
  deploymentOf,
  groupedCheckouts,
  PRESETS,
  podRows,
  resolveConnectTarget,
} from "../src";

const preset = PRESETS.find((p) => p.id === "16-k8s-liveness-db");
if (!preset) throw new Error("missing preset 16-k8s-liveness-db");
const d = preset.design;

test("grouping", () => {
  expect(deploymentOf(d, "checkout")).toBe("dep");
  expect([...groupedCheckouts(d)]).toEqual([["dep", "checkout"]]);
});

test("connect to a grouped checkout lands on its deployment", () => {
  const bare = {
    ...d,
    boxes: [...d.boxes, { id: "hpa-1", kind: "autoscaler", ...boxDefaults("autoscaler") }],
  } as Design;
  expect(resolveConnectTarget(bare, "hpa-1", "checkout")).toBe("dep");
  expect(resolveConnectTarget(bare, "lb", "checkout")).toBe("checkout");
});

test("pod rows from gauges", () => {
  const bucket = {
    start_ns: 0,
    end_ns: 1e8,
    counters: {},
    histograms: {},
    gauges: {
      'pod_phase{box="dep",pod="0"}': 4,
      'pod_cpu_pct{box="dep",pod="0"}': 64,
      'pod_phase{box="dep",pod="1"}': 6,
      'pod_phase{box="dep",pod="2"}': 0,
    },
  } as BucketSnapshot;
  expect(podRows("dep", bucket, 3)).toEqual([
    { slot: 0, phase: "ready", cpuPct: 64 },
    { slot: 1, phase: "backoff", cpuPct: 0 },
  ]);
});
