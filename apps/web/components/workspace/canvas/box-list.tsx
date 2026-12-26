"use client";

import { CATALOGUE, hotBoxes } from "@failcraft/sim-flashsale-ui";
import { useMemo } from "react";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";
import { params } from "@/lib/workspace/load";

/** Narrow screens: the design as a tappable list instead of a 27%-zoom canvas. */
export function BoxList() {
  const store = useWorkspaceStore();
  const design = useWorkspace((s) => params(s.doc).design);
  const selection = useWorkspace((s) => s.selection);
  const parsed = useWorkspace((s) => s.run.parsed);
  const hot = useMemo(() => (parsed ? hotBoxes(parsed) : new Set<string>()), [parsed]);
  const name = (id: string) => design.boxes.find((b) => b.id === id)?.id ?? id;
  return (
    <ul aria-label="Design boxes" className="flex flex-col gap-2 p-4">
      {design.boxes.map((b) => {
        const to = design.links.filter((l) => l.from === b.id).map((l) => name(l.to));
        const selected = selection?.kind === "box" && selection.id === b.id;
        return (
          <li key={b.id}>
            <button
              type="button"
              data-testid={`node-${b.id}`}
              data-hot={hot.has(b.id)}
              aria-pressed={selected}
              onClick={() => {
                store.getState().select({ kind: "box", id: b.id });
                document.getElementById("inspector-panel")?.scrollIntoView?.({ block: "start" });
              }}
              className={cn(
                "flex w-full min-w-0 flex-col rounded-xl bg-bg-100 px-4 py-3 text-left shadow-[var(--line)]",
                hot.has(b.id) && "bg-red-bg shadow-[0_0_0_1px_var(--red-line)]",
                selected && "shadow-[0_0_0_1.5px_var(--accent),0_0_0_6px_var(--accent-ring)]",
              )}
            >
              <span className="flex items-center gap-2 text-[15px] font-medium">
                {CATALOGUE[b.kind].label}
                {hot.has(b.id) && <span className="text-[13px] text-red">failing</span>}
              </span>
              <span className="truncate text-[13px] text-gray-900">
                {b.id}
                {to.length > 0 && ` → ${to.join(", ")}`}
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}
