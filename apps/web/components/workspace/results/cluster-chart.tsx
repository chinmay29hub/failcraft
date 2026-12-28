"use client";

import type { FlashSaleParams } from "@failcraft/schema-ts";
import { fmtSeconds } from "@failcraft/sim-flashsale-ui";
import { useMemo } from "react";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import { type ClusterPoint, clusterCaptions, clusterSeries, hasK8s } from "./cluster-series";

const W = 300;
const H = 40;

function Spark({
  label,
  pts,
  pick,
  fmt,
  playhead,
}: {
  label: string;
  pts: ClusterPoint[];
  pick: (p: ClusterPoint) => number | null;
  fmt: (v: number) => string;
  /** 0..1 position of the playback cursor, or null when there is nothing to track. */
  playhead: number | null;
}) {
  const vals = pts.map(pick);
  const nums = vals.filter((v): v is number => v !== null);
  const peak = Math.max(...nums, 0);
  const max = peak || 1; // scale only: an all-zero row stays flat
  const last = Math.max(pts.length - 1, 1);
  const d = vals
    .flatMap((v, i) => (v === null ? [] : [`${(i / last) * W},${H - (v / max) * (H - 2) - 1}`]))
    .join(" ");
  return (
    <div className="min-w-0">
      <p className="text-[13px] text-gray-900">
        {label}:{" "}
        <span className="font-mono tabular-nums">
          {nums.length ? `peak ${fmt(peak)}` : "no data"}
        </span>
      </p>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        className="h-10 w-full"
        role="img"
        aria-label={`${label} over time`}
      >
        <polyline
          points={d}
          fill="none"
          stroke="currentColor"
          strokeWidth={1.5}
          vectorEffect="non-scaling-stroke"
          className="text-accent"
        />
        {nums.length > 0 && playhead !== null && (
          <line
            data-testid="playhead"
            x1={playhead * W}
            x2={playhead * W}
            y1={0}
            y2={H}
            stroke="currentColor"
            strokeWidth={1}
            vectorEffect="non-scaling-stroke"
            className="text-gray-500"
          />
        )}
      </svg>
    </div>
  );
}

/** Pods, queue and p99 per bucket: the incident is visible even when every check passes. */
export function ClusterChart() {
  const t = useWorkspace((s) => s.playback.t_ns);
  const v = useWorkspace((s) => ({
    buckets: s.run.buckets,
    params: (s.run.request ?? s.doc.request).params as FlashSaleParams,
  }));
  const k8s = hasK8s(v.params);
  const pts = useMemo(() => (k8s ? clusterSeries(v.params, v.buckets) : []), [k8s, v]);
  if (!k8s || pts.length === 0) return null;
  const cap = clusterCaptions(pts);
  const span = pts[pts.length - 1].t_ns - pts[0].t_ns;
  const playhead = span > 0 ? Math.min(Math.max((t - pts[0].t_ns) / span, 0), 1) : null;
  return (
    <section
      aria-label="Cluster chart"
      data-testid="cluster-chart"
      className="grid basis-full gap-3 sm:grid-cols-3"
    >
      <h2 className="sr-only">Cluster</h2>
      <Spark
        label="Ready pods"
        pts={pts}
        pick={(p) => p.ready}
        fmt={(n) => `${n}`}
        playhead={playhead}
      />
      <Spark
        label="Queue depth"
        pts={pts}
        pick={(p) => p.queue}
        fmt={(n) => `${Math.round(n)}`}
        playhead={playhead}
      />
      <Spark
        label="p99 latency"
        pts={pts}
        pick={(p) => p.p99_ns}
        fmt={(n) => `${(n / 1e6).toFixed(0)} ms`}
        playhead={playhead}
      />
      <Spark
        label="Restarts per bucket"
        pts={pts}
        pick={(p) => p.restarts}
        fmt={(n) => `${n}`}
        playhead={playhead}
      />
      <Spark
        label="Rejected requests"
        pts={pts}
        pick={(p) => p.rejected}
        fmt={(n) => `${Math.round(n)}`}
        playhead={playhead}
      />
      <p data-testid="cluster-captions" className="col-span-full text-[13px] text-gray-900">
        {cap.peakP99 &&
          `Peak p99 ${cap.peakP99.ms.toFixed(0)} ms at ${fmtSeconds(cap.peakP99.t_ns, 3)}. `}
        {cap.minReady && `Min ready pods ${cap.minReady.n} of ${cap.minReady.of}. `}
        Rejected requests sum the buyers&apos; error, timeout, throttled, blocked and limit-exceeded
        outcomes; error reasons are not recorded over time.
      </p>
    </section>
  );
}
