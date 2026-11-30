"use client";

import type { FlashSaleParams } from "@failcraft/schema-ts";
import { bucketAt, type Stat, type StatId, selectStats } from "@failcraft/sim-flashsale-ui";
import { OctagonX, TriangleAlert } from "lucide-react";
import { useMemo } from "react";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";

const TONE = {
  fail: { value: "text-red", icon: OctagonX, text: "failing" },
  warn: { value: "text-amber", icon: TriangleAlert, text: "warning" },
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
  const v = useWorkspace((s) => ({
    buckets: s.run.buckets,
    t_ns: s.playback.t_ns,
    summary: s.run.parsed,
    request: s.run.request ?? s.doc.request,
  }));
  const stats = useMemo(() => {
    const all = selectStats(v.buckets, bucketAt(v.buckets, v.t_ns), {
      params: v.request.params as FlashSaleParams,
      summary: v.summary,
      engine: v.request.engine,
    });
    return ids ? ids.flatMap((id) => all.filter((s) => s.id === id)) : all;
  }, [v, ids]);
  return (
    <section
      aria-label="Run metrics"
      className={className ?? "mt-4 grid grid-cols-2 gap-4 md:grid-cols-3 xl:grid-cols-6"}
    >
      {stats.map((s) => (
        <Card key={s.id} stat={s} />
      ))}
    </section>
  );
}
