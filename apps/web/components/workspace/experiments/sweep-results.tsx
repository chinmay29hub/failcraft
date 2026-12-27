"use client";

import type { RunRequest } from "@failcraft/schema-ts";
import {
  fmtAxisValue,
  fmtMetric,
  originLabel,
  SWEEP_METRICS,
  type SweepMetricId,
} from "@failcraft/sim-flashsale-ui";
import { OctagonX } from "lucide-react";
import { BarChart } from "@/components/charts/bar-chart";
import { Heatmap } from "@/components/charts/heatmap";
import { LineChart } from "@/components/charts/line-chart";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import type { PointResult } from "@/lib/experiments/pool";
import { type Axis, axisValues, type Point, toCsv } from "@/lib/experiments/sweep";
import { download, fileSlug } from "@/lib/workspace/files";

const TH = "h-10 px-4 text-left text-xs font-medium text-gray-900";
const TD = "h-12 px-4 align-middle";

/** A point's label in the workspace title: `"<axis> = <value>"`, joined by commas. */
export const pointLabel = (axes: Axis[], p: Point): string =>
  axes.map((a, k) => `${a.field.label} = ${fmtAxisValue(a.field, p.values[k])}`).join(", ");

const metricOf = (r: PointResult | undefined, id: SweepMetricId): number | null =>
  r?.status === "done" ? r.metrics[id] : null;

function Chart({
  axes,
  points,
  results,
  metric,
  caption,
}: {
  axes: Axis[];
  points: Point[];
  results: (PointResult | undefined)[];
  metric: (typeof SWEEP_METRICS)[number];
  caption: string;
}) {
  const [a, b] = axes;
  const title = `${metric.label} by ${a.field.label}${b ? ` and ${b.field.label}` : ""}`;
  const formatY = (v: number) => fmtMetric(metric.id, v);
  if (b) {
    const [rows, cols] = [axisValues(a), axisValues(b)];
    return (
      <Heatmap
        title={title}
        caption={caption}
        xLabel={b.field.label}
        yLabel={a.field.label}
        rows={rows.map((v) => fmtAxisValue(a.field, v))}
        cols={cols.map((v) => fmtAxisValue(b.field, v))}
        cells={rows.map((_, i) =>
          cols.map((_, j) => metricOf(results[i * cols.length + j], metric.id)),
        )}
        format={formatY}
      />
    );
  }
  if (a.field.type === "enum")
    return (
      <BarChart
        title={title}
        caption={caption}
        xLabel={a.field.label}
        yLabel={metric.label}
        bars={points.map((p) => ({
          label: fmtAxisValue(a.field, p.values[0]),
          value: metricOf(results[p.index], metric.id),
        }))}
        formatY={formatY}
      />
    );
  return (
    <LineChart
      title={title}
      caption={caption}
      xLabel={a.field.label}
      yLabel={metric.label}
      points={points.map((p) => ({
        x: p.values[0] as number,
        y: metricOf(results[p.index], metric.id),
      }))}
      formatX={(v) => fmtAxisValue(a.field, v)}
      formatY={formatY}
      markers
    />
  );
}

function Status({ r, running }: { r: PointResult | undefined; running: boolean }) {
  if (!r) return <span className="text-gray-900">{running ? "Waiting" : "Not run"}</span>;
  if (r.status === "done") return <span>Done</span>;
  return (
    <span className="inline-flex items-start gap-1.5 text-red">
      <OctagonX aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
      <span>
        Failed <span className="text-gray-1000">{r.message}</span>
      </span>
    </span>
  );
}

/** One chart per chosen metric, then every point as a table row with its numbers. */
export function SweepResults({
  name,
  base,
  axes,
  points,
  results,
  metrics,
  running,
  onOpenPoint,
}: {
  name: string;
  base: RunRequest;
  axes: Axis[];
  points: Point[];
  results: (PointResult | undefined)[];
  metrics: SweepMetricId[];
  running: boolean;
  onOpenPoint(request: RunRequest, label: string): void;
}) {
  const caption = `${originLabel(base.engine)} · seed ${base.seed} · ${points.length} points`;
  const chosen = SWEEP_METRICS.filter((m) => metrics.includes(m.id));
  return (
    <>
      <section className="mt-6">
        <h2 className="mb-3 text-base font-semibold">Charts</h2>
        <div className="grid gap-6 lg:grid-cols-2">
          {chosen.map((m) => (
            <Card key={m.id} className="min-w-0 p-6">
              <Chart axes={axes} points={points} results={results} metric={m} caption={caption} />
            </Card>
          ))}
        </div>
      </section>
      <div className="mt-6 mb-3 flex items-center justify-between gap-4">
        <h2 className="text-base font-semibold">Points</h2>
        <Button
          variant="outline"
          disabled={running}
          onClick={() =>
            download(
              `failcraft-sweep-${fileSlug(name)}-${base.seed}.csv`,
              new TextEncoder().encode(toCsv({ axes, points, results })),
              "text/csv",
            )
          }
        >
          Export CSV
        </Button>
      </div>
      <Card className="overflow-x-auto" role="region" aria-label="Sweep results" tabIndex={0}>
        <table className="w-full text-sm">
          <caption className="sr-only">Sweep results</caption>
          <thead className="border-b border-gray-400">
            <tr>
              {[...axes.map((a) => a.field.label), ...SWEEP_METRICS.map((m) => m.label)].map(
                (h) => (
                  <th key={h} scope="col" className={TH}>
                    {h}
                  </th>
                ),
              )}
              <th scope="col" className={TH}>
                Status
              </th>
              <th scope="col" className={TH}>
                Result hash
              </th>
              <th scope="col" className={TH}>
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-gray-300">
            {points.map((p) => {
              const r = results[p.index];
              return (
                <tr key={p.index}>
                  {axes.map((a, k) => (
                    <td key={a.field.id} className={`${TD} font-mono tabular-nums`}>
                      {fmtAxisValue(a.field, p.values[k])}
                    </td>
                  ))}
                  {SWEEP_METRICS.map((m) => (
                    <td key={m.id} className={`${TD} font-mono tabular-nums whitespace-nowrap`}>
                      {fmtMetric(m.id, metricOf(r, m.id))}
                    </td>
                  ))}
                  <td className={TD}>
                    <Status r={r} running={running} />
                  </td>
                  <td
                    data-testid={`point-hash-${p.index}`}
                    className={`${TD} font-mono tabular-nums`}
                  >
                    {r?.status === "done" ? r.result_hash : ""}
                  </td>
                  <td className={`${TD} text-right whitespace-nowrap`}>
                    {r?.status === "done" && (
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => onOpenPoint(p.request, pointLabel(axes, p))}
                      >
                        Open in workspace
                      </Button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </Card>
    </>
  );
}
