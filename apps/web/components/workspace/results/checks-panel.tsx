"use client";

import type { CheckId } from "@failcraft/schema-ts";
import {
  CHECK_LABEL,
  CHECK_ORDER,
  checkInterval,
  checkValue,
  latencyCheck,
  witnessGroups,
} from "@failcraft/sim-flashsale-ui";
import Link from "next/link";
import { useEffect, useMemo, useRef } from "react";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";

const STATUS = {
  fail: { text: "FAIL", tone: "bg-red-bg text-red" },
  pass: { text: "PASS", tone: "bg-green-bg text-green" },
  warn: { text: "WARN", tone: "bg-amber-bg text-amber" },
} as const;

export function ChecksPanel() {
  const store = useWorkspaceStore();
  const { parsed, focus, status, runId, flow } = useWorkspace((s) => ({
    flow: (s.run.request ?? s.doc.request).engine === "flow",
    parsed: s.run.parsed,
    focus: s.focus,
    status: s.run.status,
    runId: s.run.runId,
  }));
  const done = status === "done";
  // Announce only a run that finished while this panel was mounted, never a loaded or reopened one.
  const sawRunning = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (status === "running") sawRunning.current = runId;
  }, [status, runId]);
  const rows = useMemo(
    () =>
      parsed
        ? CHECK_ORDER.flatMap((id) => {
            const check = parsed.checks.find((c) => c.id === id);
            return check ? [{ check, canFocus: witnessGroups(parsed, id).length > 0 }] : [];
          })
        : [],
    [parsed],
  );
  const open = (id: CheckId) => store.getState().setFocus({ check: id, group: 0 });
  // Warn-only latency row: speed, not correctness, so it can WARN but never FAIL the run.
  const latency = parsed ? latencyCheck(parsed.latency.p99_ns) : null;
  const undersold = rows.find((r) => r.check.id === "undersold")?.check;
  const count = (st: keyof typeof STATUS) =>
    rows.filter((r) => r.check.status === st).length + (latency?.status === st ? 1 : 0);
  // Stat cards stay quiet while playing; this one polite line says when a run is done.
  const announce = !(done && sawRunning.current === runId)
    ? ""
    : parsed
      ? `Run finished: ${count("fail")} failing, ${count("warn")} warning, ${count("pass")} passing.`
      : "Run finished. Couldn't read results.";
  return (
    <Card className="min-w-0">
      <div className="flex h-[60px] items-center justify-between border-b px-6">
        <h2 className="text-base leading-6 font-semibold tracking-[-0.32px]">Correctness checks</h2>
        <Badge>{flow ? "Estimated" : "Exact counts"}</Badge>
      </div>
      {parsed ? (
        <>
          <ul className="divide-y divide-gray-300">
            {rows.map(({ check, canFocus }) => {
              const { text, tone } = STATUS[check.status];
              return (
                <li key={check.id}>
                  <button
                    type="button"
                    aria-pressed={focus?.check === check.id}
                    aria-disabled={canFocus ? undefined : true}
                    onClick={() => canFocus && open(check.id)}
                    className={cn(
                      "flex h-[52px] w-full items-center gap-3 px-6 text-left text-sm hover:bg-gray-100 aria-pressed:bg-gray-100",
                      !canFocus && "cursor-default hover:bg-transparent",
                    )}
                  >
                    <span
                      className={cn(
                        "min-w-[52px] rounded-md px-2 text-center font-mono text-xs leading-5 font-medium",
                        tone,
                      )}
                    >
                      {text}
                    </span>
                    {CHECK_LABEL[check.id]}
                    <span className="ml-auto text-right font-mono tabular-nums text-gray-900">
                      {checkValue(check)}
                      {flow && (
                        <span className="block text-xs text-gray-700">{checkInterval(check)}</span>
                      )}
                    </span>
                  </button>
                </li>
              );
            })}
            {latency && (
              <li>
                <div className="flex h-[52px] w-full items-center gap-3 px-6 text-left text-sm">
                  <span
                    className={cn(
                      "min-w-[52px] rounded-md px-2 text-center font-mono text-xs leading-5 font-medium",
                      STATUS[latency.status].tone,
                    )}
                  >
                    {STATUS[latency.status].text}
                  </span>
                  Latency p99 (warn-only)
                  <span className="ml-auto text-right font-mono tabular-nums text-gray-900">
                    {flow ? "≈ " : ""}
                    {latency.value}
                    <span className="block text-xs text-gray-700">target {latency.targetMs}ms</span>
                  </span>
                </div>
              </li>
            )}
          </ul>
          {undersold && undersold.status === "fail" && (
            <p className="border-t px-6 py-3.5 text-[13px] text-gray-900">
              Undersold counts false sold-outs: buyers told &ldquo;sold out&rdquo; while stock still
              existed somewhere (another bucket, or a returned unit not yet back). The stock can
              still sell out later — the harm is the buyers turned away early, not unsold stock at
              the end.
            </p>
          )}
          <p className="border-t px-6 py-3.5 text-[13px] text-gray-900">
            {flow ? (
              <>
                Flow engine: every count is an estimate with a 90% interval.{" "}
                <Link href="/docs/flow-engine/" className="underline">
                  How accurate is it?
                </Link>
              </>
            ) : (
              "Exact engine: every count is exact, not an estimate."
            )}
          </p>
        </>
      ) : (
        <p className="px-6 py-8 text-gray-900">
          {done ? "Couldn't read results." : "Run the design to check correctness."}
        </p>
      )}
      <p role="status" className="sr-only">
        {announce}
      </p>
    </Card>
  );
}
