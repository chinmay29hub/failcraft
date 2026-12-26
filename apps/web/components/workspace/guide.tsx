"use client";

import { CHECK_LABEL, CHECK_ORDER, checkValue } from "@failcraft/sim-flashsale-ui";
import { Circle, CircleCheck, OctagonX, Play, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { useWorkspaceTabs } from "@/components/workspace/workspace";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";
import { frontierNs } from "@/lib/workspace/playback";
import { isStale } from "@/lib/workspace/store";

/** What the run found, in a sentence: the first failing check, else "all pass", else how to start. */
export function ResultHeadline({
  onRun,
  onTryFix,
}: {
  onRun?(): void;
  onTryFix?(presetId: string): void;
} = {}) {
  const store = useWorkspaceStore();
  const { status, parsed, stale, atEnd, playing, preset } = useWorkspace((s) => ({
    status: s.run.status,
    parsed: s.run.parsed,
    stale: isStale(s),
    atEnd: s.playback.t_ns >= frontierNs(s.run.buckets),
    playing: s.playback.playing,
    preset: s.doc.preset,
  }));
  const checks = parsed
    ? CHECK_ORDER.flatMap((id) => parsed.checks.filter((c) => c.id === id))
    : [];
  const failing = checks.filter((c) => c.status === "fail");
  const first = failing[0];
  const shell =
    "flex min-h-[90px] flex-wrap max-sm:min-h-[112px] items-center justify-between gap-4 rounded-xl px-6 py-5";
  // Edited since the last run: the old verdict would mislead, so grey it and ask for a re-run.
  if (stale && status !== "running")
    return (
      <div className={cn(shell, "bg-bg-100 text-gray-900 shadow-[var(--line)]")}>
        <p role="status" className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">
          Edited. Re-run to update the results.
        </p>
        {onRun && (
          <Button onClick={onRun}>
            <Play aria-hidden="true" />
            Run
          </Button>
        )}
      </div>
    );
  // The verdict is for the whole run: until playback reaches the end, say so instead of PASS.
  if (status === "running" || (parsed && !atEnd))
    return (
      <p role="status" className={cn(shell, "bg-accent-bg shadow-[0_0_0_1px_var(--accent-line)]")}>
        <span className="text-xl leading-[26px] font-semibold">
          {status === "running" || playing
            ? "Running the sale…"
            : "Paused. The verdict shows at the end."}
        </span>
      </p>
    );
  if (!parsed || status === "error")
    return (
      <div className={cn(shell, "bg-bg-100 shadow-[var(--line)]")}>
        <div>
          <p className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">No results yet</p>
          <p className="mt-1 text-sm text-gray-900">
            Press Run to see whether this design oversells, and where it breaks.
          </p>
        </div>
      </div>
    );
  if (!first)
    return (
      <div
        role="status"
        className={cn(shell, "justify-start bg-green-bg shadow-[0_0_0_1px_var(--green-bg)]")}
      >
        <CircleCheck aria-hidden="true" className="size-6 text-green" />
        <p className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">
          <span className="text-green">PASS</span> All {checks.length} checks passed. Nothing was
          oversold.
        </p>
      </div>
    );
  const others = failing.length - 1;
  return (
    <div role="status" className={cn(shell, "bg-red-bg shadow-[0_0_0_1px_var(--red-line)]")}>
      <div className="flex items-center gap-3">
        <OctagonX aria-hidden="true" className="size-6 shrink-0 text-red" />
        <p className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">
          <span className="text-red">FAIL</span>{" "}
          {first.id === "oversold"
            ? `${checkValue(first)} units sold beyond the stock.`
            : `${CHECK_LABEL[first.id]}: ${checkValue(first)}.`}
          {others > 0 && (
            <span className="text-gray-900">
              {" "}
              {others} more check{others > 1 ? "s" : ""} failing.
            </span>
          )}
        </p>
      </div>
      <div className="flex flex-wrap gap-2">
        {first.id === "oversold" && preset !== FIX && onTryFix && (
          <Button onClick={() => onTryFix(FIX)}>Try the fix: conditional-update</Button>
        )}
        <Button
          variant="outline"
          onClick={() => store.getState().setFocus({ check: first.id, group: 0 })}
        >
          Show where it broke
        </Button>
      </div>
    </div>
  );
}

const FIX = "04-conditional-update";
const KEY = "failcraft:guide-dismissed";
const read = () => {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
};

/** Three dismissible first-run steps. Each step ticks off as the user does it. */
export function GuideStrip({ onRun }: { onRun(): void }) {
  const { tab, setTab, compared } = useWorkspaceTabs();
  const preset = useWorkspace((s) => s.doc.preset);
  const ran = useWorkspace((s) => s.run.status === "done");
  // Rendered on the server; a pre-hydration script + globals.css hide it when dismissed, so no layout shift.
  const [hidden, setHidden] = useState(false);
  const [start] = useState(preset);
  const [seen, setSeen] = useState({ ran: false, switched: false, compared: false });
  useEffect(() => setHidden(read()), []);
  useEffect(() => {
    setSeen((p) => ({
      ran: p.ran || ran,
      switched: p.switched || preset !== start,
      compared: p.compared || !!compared || tab === "compare",
    }));
  }, [ran, preset, start, tab, compared]);
  if (hidden) return null;
  const dismiss = () => {
    try {
      localStorage.setItem(KEY, "1");
    } catch {}
    setHidden(true);
  };
  const steps = [
    { done: seen.ran, label: "Start the sale", hint: "Watch buyers hit the stock.", act: onRun },
    {
      done: seen.switched,
      label: "Break it or fix it",
      hint: "Pick another strategy.",
      act: () => document.getElementById("strategy-select")?.focus(),
    },
    {
      done: seen.compared,
      label: "Compare",
      hint: "Runs side by side.",
      act: () => setTab("compare"),
    },
  ];
  return (
    <Card data-testid="guide" aria-label="Getting started" className="px-6 py-5">
      <div className="flex items-start justify-between gap-4">
        <h2 className="text-sm font-medium">Getting started</h2>
        <Button variant="ghost" size="sm" aria-label="Dismiss getting started" onClick={dismiss}>
          <X aria-hidden="true" />
          Dismiss
        </Button>
      </div>
      <ol className="-mx-3 mt-2 grid gap-2 sm:grid-cols-3">
        {steps.map((s, i) => (
          <li key={s.label}>
            <button
              type="button"
              onClick={s.act}
              className="flex w-full items-start gap-3 rounded-lg px-3 py-2 text-left hover:bg-gray-100"
            >
              {s.done ? (
                <CircleCheck aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-green" />
              ) : (
                <Circle aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-gray-700" />
              )}
              <span>
                <span className="block text-sm font-medium">
                  {i + 1}. {s.label}
                  {s.done && <span className="sr-only"> (done)</span>}
                </span>
                <span className="block text-[13px] text-gray-900">{s.hint}</span>
              </span>
            </button>
          </li>
        ))}
      </ol>
    </Card>
  );
}
