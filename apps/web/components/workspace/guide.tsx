"use client";

import { CHECK_LABEL, CHECK_ORDER, checkValue, latencyCheck } from "@failcraft/sim-flashsale-ui";
import { Circle, CircleCheck, OctagonX, Play, X } from "lucide-react";
import { useEffect, useReducer, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  type GuideProgress,
  restoreFocusAfterDismiss,
  useWorkspaceTabs,
} from "@/components/workspace/workspace";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";
import { frontierNs } from "@/lib/workspace/playback";
import { isStale } from "@/lib/workspace/store";
import { showWhereItBroke } from "@/lib/workspace/where";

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
  const [note, setNote] = useState<string | null>(null);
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
  // The verdict is for the whole run: while it plays, say so instead of PASS. Paused, show it.
  if (status === "running" || (parsed && !atEnd && playing))
    return (
      <p role="status" className={cn(shell, "bg-accent-bg shadow-[0_0_0_1px_var(--accent-line)]")}>
        <span className="text-xl leading-[26px] font-semibold">
          {status === "running" ? "Running the sale…" : "Replaying the run…"}
        </span>
      </p>
    );
  if (!parsed || status === "error")
    return (
      <div className={cn(shell, "bg-bg-100 shadow-[var(--line)]")}>
        <div>
          <p className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">No results yet</p>
          <p className="mt-1 text-sm text-gray-900">
            Nothing has run yet. Press Run to see whether this design oversells, and where it
            breaks.
          </p>
        </div>
        {onRun && (
          <Button onClick={onRun}>
            <Play aria-hidden="true" />
            Run
          </Button>
        )}
      </div>
    );
  if (!first) {
    const latency = latencyCheck(parsed.latency.p99_ns);
    const warnings = [
      ...checks.filter((c) => c.status === "warn").map((c) => CHECK_LABEL[c.id]),
      ...(latency.status === "warn"
        ? [`latency p99 ${latency.value} over the ${latency.targetMs}ms target`]
        : []),
    ];
    return (
      <div
        role="status"
        className={cn(shell, "justify-start bg-green-bg shadow-[0_0_0_1px_var(--green-bg)]")}
      >
        <CircleCheck aria-hidden="true" className="size-6 text-green" />
        <p className="text-xl leading-[26px] font-semibold tracking-[-0.4px]">
          <span className="text-green">PASS</span>{" "}
          {warnings.length > 0
            ? `Correct, with ${warnings.length} warning${warnings.length > 1 ? "s" : ""}: ${warnings.join("; ")}.`
            : `All ${checks.length} checks passed. Nothing was oversold.`}
        </p>
      </div>
    );
  }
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
          onClick={() => {
            const found = showWhereItBroke(store, first.id);
            setNote(
              found
                ? null
                : `${CHECK_LABEL[first.id]} is a whole-run total, so there is no single moment to jump to.`,
            );
            if (!found) return;
            document.getElementById("timeline")?.scrollIntoView({ block: "center" });
            document.getElementById("events-panel")?.focus({ preventScroll: true });
          }}
        >
          Show where it broke
        </Button>
        {note && (
          <p role="status" className="basis-full text-[13px] text-gray-900">
            {note}
          </p>
        )}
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

/**
 * Three dismissible first-run steps. A step ticks when the visitor does it: run once, run a
 * second strategy, open Compare. The first open step is the one to do next.
 */
export function GuideStrip({ onRun }: { onRun(): void }) {
  const { tab, setTab, compared, guide } = useWorkspaceTabs();
  const preset = useWorkspace((s) => s.doc.preset);
  const ran = useWorkspace((s) => s.run.status === "done");
  // Rendered on the server; a pre-hydration script + globals.css hide it when dismissed, so no layout shift.
  const [hidden, setHidden] = useState(false);
  // Progress is kept by <Workspace>, so it survives a visit to another tab (this strip unmounts there).
  const [own] = useState<GuideProgress>(() => ({ ranPresets: [], doneRuns: [] }));
  const progress = guide ?? own;
  const [, bump] = useReducer((n: number) => n + 1, 0);
  const [compareSeen, setCompareSeen] = useState(false);
  const runId = useWorkspace((s) => s.run.runId);
  useEffect(() => setHidden(read()), []);
  useEffect(() => {
    // Presets that finished a run this visit. A link that opens on another preset is not "switching".
    if (ran && runId && !progress.doneRuns.includes(runId)) {
      progress.doneRuns.push(runId);
      if (preset && !progress.ranPresets.includes(preset)) progress.ranPresets.push(preset);
      bump();
    }
  }, [ran, runId, preset, progress]);
  useEffect(() => {
    if (compared || tab === "compare") setCompareSeen(true);
  }, [compared, tab]);
  const ranPresets = progress.ranPresets;
  const doneRuns = progress.doneRuns;
  const seen = {
    ran: ranPresets.length >= 1,
    switched: ranPresets.length >= 2,
    // shortcut: counts runs finished this visit, not saved ones; upgrade if Compare exposes its run count.
    compared: compareSeen && doneRuns.length >= 2,
  };
  if (hidden) return null;
  const dismiss = (e: React.MouseEvent<HTMLButtonElement>) => {
    try {
      localStorage.setItem(KEY, "1");
    } catch {}
    restoreFocusAfterDismiss(e.currentTarget);
    setHidden(true);
  };
  const steps = [
    { done: seen.ran, label: "Start the sale", hint: "Watch buyers hit the stock.", act: onRun },
    {
      done: seen.switched,
      label: "Break it or fix it",
      hint: "Run a different strategy.",
      act: () => document.getElementById("strategy-select")?.focus(),
    },
    {
      done: seen.compared,
      label: "Compare",
      hint: "Runs side by side.",
      act: () => setTab("compare"),
    },
  ];
  const next = steps.findIndex((s) => !s.done);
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
              aria-current={i === next ? "step" : undefined}
              className={cn(
                "flex w-full items-start gap-3 rounded-lg px-3 py-2 text-left hover:bg-gray-100",
                i === next && "bg-accent-bg shadow-[0_0_0_1px_var(--accent-line)]",
              )}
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
                  {i === next && <span className="sr-only"> (next step)</span>}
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
