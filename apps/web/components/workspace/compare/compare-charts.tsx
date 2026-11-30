"use client";

import { COMPARE_SERIES, type SeriesId, seriesOf } from "@failcraft/sim-flashsale-ui";
import { useEffect, useRef } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";
import type { CompareRun } from "@/lib/workspace/compare";
import { SERIES_DASH } from "./compare-tab";

const HEIGHT = 220;

const token = (name: string) =>
  getComputedStyle(document.documentElement).getPropertyValue(name).trim();

function Chart({ runs, id, label }: { runs: CompareRun[]; id: SeriesId; label: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ink = token("--gray-900");
    const line = { stroke: token("--gray-300"), width: 1 };
    const axis = { stroke: ink, grid: line, ticks: line };
    const plot = new uPlot(
      {
        width: el.clientWidth,
        height: HEIGHT,
        legend: { show: false },
        cursor: { sync: { key: "compare" } },
        scales: { x: { time: false } },
        axes: [{ ...axis, label: "Time (s)" }, axis],
        series: [
          {},
          ...runs.map((r, i) => ({
            label: r.label,
            stroke: token(`--series-${i + 1}`),
            dash: SERIES_DASH[i],
            width: 2,
            points: { show: false },
          })),
        ],
      },
      uPlot.join(runs.map((r) => seriesOf(r, id))),
      el,
    );
    const ro = new ResizeObserver(([entry]) =>
      plot.setSize({ width: Math.floor(entry.contentRect.width), height: HEIGHT }),
    );
    ro.observe(el);
    return () => {
      ro.disconnect();
      plot.destroy();
    };
  }, [runs, id]);
  return (
    <div
      ref={box}
      role="img"
      aria-label={`${label} over time for runs ${runs.map((r) => r.label).join(", ")}`}
    />
  );
}

/** One uPlot line chart per compared series, cursors synced across charts. */
export default function CompareCharts({ runs }: { runs: CompareRun[] }) {
  return (
    <div className="mt-4 grid gap-4 lg:grid-cols-3">
      {COMPARE_SERIES.map(({ id, label }) => (
        <figure key={id} className="min-w-0 rounded-xl bg-bg-100 p-4 shadow-[var(--line)]">
          <figcaption className="mb-2 text-sm font-medium">{label}</figcaption>
          <Chart runs={runs} id={id} label={label} />
        </figure>
      ))}
    </div>
  );
}
