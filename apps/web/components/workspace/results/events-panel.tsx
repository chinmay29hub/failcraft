"use client";

import {
  CHECK_ORDER,
  CHECK_WHY,
  eventRows,
  eventView,
  witnessGroups,
} from "@failcraft/sim-flashsale-ui";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";

const ROW =
  "grid h-10 grid-cols-[110px_100px_80px_1fr] items-center border-b border-gray-300 px-6 last:border-b-0";

export function EventsPanel() {
  const store = useWorkspaceStore();
  const { parsed, focus, flow } = useWorkspace((s) => ({
    parsed: s.run.parsed,
    focus: s.focus,
    flow: (s.run.request ?? s.doc.request).engine === "flow",
  }));
  const groups = parsed && focus ? witnessGroups(parsed, focus.check) : [];
  const g = Math.min(focus?.group ?? 0, groups.length - 1);
  const group = groups[g];
  const first = group?.[0];
  const go = (to: number) => focus && store.getState().setFocus({ check: focus.check, group: to });
  const anyEvents = parsed && CHECK_ORDER.some((id) => witnessGroups(parsed, id).length > 0);

  return (
    <Card className="min-w-0">
      <div className="flex h-[60px] items-center justify-between gap-3 border-b px-6">
        <h2 className="text-base leading-6 font-semibold tracking-[-0.32px]">
          {focus ? CHECK_WHY[focus.check] : "Causal events"}
        </h2>
        {first && <Badge className="font-mono">{eventView(first).sku ?? first.box}</Badge>}
      </div>
      {group && focus ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-3 border-b px-6 py-2">
            <span className="text-[13px] text-gray-900 tabular-nums">
              Violation {g + 1} of {groups.length}
            </span>
            <div className="flex gap-2">
              <Button variant="outline" size="sm" disabled={g === 0} onClick={() => go(g - 1)}>
                Previous violation
              </Button>
              <Button
                variant="outline"
                size="sm"
                disabled={g === groups.length - 1}
                onClick={() => go(g + 1)}
              >
                Next violation
              </Button>
            </div>
          </div>
          <section
            id="events-panel"
            className="overflow-x-auto"
            aria-label="Events behind the check"
            // biome-ignore lint/a11y/noNoninteractiveTabindex: Keyboard users need to scroll the table on narrow screens.
            tabIndex={0}
          >
            <table className="block w-full min-w-[640px] font-mono text-[13px]">
              <caption className="sr-only">Events behind: {CHECK_WHY[focus.check]}</caption>
              <thead className="sr-only">
                <tr>
                  <th>Time</th>
                  <th>Request</th>
                  <th>Operation</th>
                  <th>Detail</th>
                </tr>
              </thead>
              <tbody className="block">
                {eventRows(group, focus.check).map((r) => (
                  <tr
                    key={r.time + r.req + r.op}
                    className={cn(ROW, r.violation && "bg-red-bg text-red")}
                  >
                    <td className={r.violation ? undefined : "text-gray-700"}>{r.time}</td>
                    <td>{r.req}</td>
                    <td>{r.op}</td>
                    <td className="whitespace-nowrap">
                      {r.detail}
                      {r.note && <span className="text-gray-700"> ← {r.note}</span>}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        </>
      ) : (
        <p className="px-6 py-8 text-gray-900">
          {!parsed
            ? "Run the design to see why checks fail."
            : flow
              ? "The flow engine tracks rates, not individual requests, so there are no events to show."
              : anyEvents
                ? "Select a check to see its events."
                : "Every check passed. Nothing to explain."}
        </p>
      )}
    </Card>
  );
}
