"use client";

import type { FlashSaleParams } from "@failcraft/schema-ts";
import {
  bucketAt,
  fmtSeconds,
  type Stat,
  type StatId,
  selectStats,
} from "@failcraft/sim-flashsale-ui";
import { OctagonX, TriangleAlert } from "lucide-react";
import { useMemo } from "react";
import { Button } from "@/components/ui/button";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";
import { frontierNs } from "@/lib/workspace/playback";
import { hasK8s, INCIDENT_NOTE, isIncidentPreset } from "./cluster-series";

const TONE = {
  fail: { value: "text-red", icon: OctagonX, text: "failing" },
  warn: { value: "text-amber", icon: TriangleAlert, text: "warning" },
} as const;

const WHY = {
  p99: "p99: 99 of 100 requests finished faster than this. It is over target, so the slowest 1% of buyers wait too long.",
  pool_wait:
    "p95: 95 of 100 requests waited less than this for a database connection. It is over target, so the pool is likely too small.",
} as const;

function Card({ stat }: { stat: Stat }) {
  const tone = stat.status === "fail" || stat.status === "warn" ? TONE[stat.status] : undefined;
  const Icon = tone?.icon;
  return (
    <div
      data-testid={`stat-${stat.id}`}
      className={cn(
        "rounded-xl px-6 py-5",
        stat.status === "fail"
          ? "bg-red-bg shadow-[0_0_0_1px_var(--red-line)]"
          : "bg-card shadow-[var(--line)]",
      )}
    >
      <p className="text-sm text-gray-900">{stat.label}</p>
      <p
        className={cn(
          "mt-2 flex items-center gap-2 text-[32px] leading-10 font-semibold tracking-[-1.28px] tabular-nums",
          tone?.value,
        )}
      >
        <span data-testid={`stat-${stat.id}-value`}>
          {stat.estimated && stat.value !== "—" && "≈ "}
          {stat.value}
        </span>
        {Icon && <Icon aria-hidden="true" className="size-5 shrink-0" />}
        {stat.estimated && stat.value !== "—" && <span className="sr-only">estimated</span>}
        {tone && <span className="sr-only">{tone.text}</span>}
      </p>
      <p className="mt-1.5 text-[13px] text-gray-900">{stat.foot}</p>
    </div>
  );
}

/**
 * Values at the playhead. No `aria-live`: playback would flood screen readers. `ids` picks and
 * orders the cards; `className` replaces the grid classes.
 */
export function StatCards({ ids, className }: { ids?: StatId[]; className?: string } = {}) {
  const store = useWorkspaceStore();
  const v = useWorkspace((s) => ({
    done: s.run.status === "done",
    buckets: s.run.buckets,
    t_ns: s.playback.t_ns,
    summary: s.run.parsed,
    request: s.run.request ?? s.doc.request,
    preset: s.doc.preset,
  }));
  const stats = useMemo(() => {
    const all = selectStats(v.buckets, bucketAt(v.buckets, v.t_ns), {
      params: v.request.params as FlashSaleParams,
      summary: v.summary,
      engine: v.request.engine,
    });
    return ids ? ids.flatMap((id) => all.filter((s) => s.id === id)) : all;
  }, [v, ids]);
  const end = frontierNs(v.buckets);
  const note =
    !ids &&
    v.done &&
    isIncidentPreset(v.preset) &&
    hasK8s(v.request.params as FlashSaleParams) &&
    v.summary?.checks.every((c) => c.status === "pass");
  const partial = v.done && v.t_ns < end;
  return (
    <section
      aria-label="Run metrics"
      className={className ?? "mt-4 grid grid-cols-2 gap-4 md:grid-cols-3 xl:grid-cols-6"}
    >
      {!ids && (
        // Fixed height, so the label appearing or changing never moves the cards.
        <div className="col-span-full flex h-8 items-center justify-between gap-3 text-[13px] text-gray-900">
          <span className="tabular-nums">
            {partial
              ? `At ${fmtSeconds(v.t_ns, 3)} of ${fmtSeconds(end, 3)}. The checks cover the whole run.`
              : v.done
                ? "Final values for the whole run."
                : ""}
          </span>
          {partial && (
            <Button variant="outline" size="sm" onClick={() => store.getState().seek(end)}>
              Jump to end
            </Button>
          )}
        </div>
      )}
      {note && (
        <p data-testid="incident-note" className="col-span-full text-[13px] text-gray-900">
          {INCIDENT_NOTE}
        </p>
      )}
      {stats.map((s) => (
        <Card key={s.id} stat={s} />
      ))}
      {/* Below the grid with reserved height, so a warning appearing mid-run never pushes the page. */}
      <div className={cn("col-span-full space-y-1", !ids && "min-h-[4.75rem] md:min-h-10")}>
        {stats.map(
          (s) =>
            s.status === "warn" &&
            s.id in WHY && (
              <p key={s.id} data-testid={`stat-${s.id}-why`} className="text-[13px] text-gray-900">
                {WHY[s.id as keyof typeof WHY]}
              </p>
            ),
        )}
      </div>
    </section>
  );
}
