"use client";

import type { PodRow, Tone } from "@failcraft/sim-flashsale-ui";
import { Handle, type Node, type NodeProps, Position } from "@xyflow/react";
import { memo } from "react";
import { cn } from "@/lib/utils";
import type { BoxNodeData } from "./flow-model";

const TONE: Record<Tone, string> = {
  default: "text-gray-900",
  warn: "text-amber",
  fail: "text-red",
};

const podTone = (p: PodRow): Tone =>
  p.phase === "backoff" || p.phase === "terminating"
    ? "fail"
    : p.phase !== "ready" || p.cpuPct >= 85
      ? "warn"
      : "default";

const POD_BAR: Record<Tone, string> = {
  default: "bg-accent",
  warn: "bg-amber",
  fail: "bg-red",
};

const HANDLE = "size-2.5 rounded-full bg-gray-700 shadow-[0_0_0_2px_var(--bg-100)] hover:bg-accent";

/** One smart box: label, a few live lines, and four connection handles (hidden when read-only). */
export const SmartBoxNode = memo(function SmartBoxNode({
  id,
  data,
  selected,
  isConnectable,
}: NodeProps<Node<BoxNodeData, "box">>) {
  const { label, icon, lines, hot, pods, managedBy } = data;
  const handle = cn(HANDLE, !isConnectable && "invisible");
  return (
    <div
      data-testid={`node-${id}`}
      data-hot={hot}
      data-selected={!!selected}
      data-managed-by={managedBy}
      className={cn(
        "group min-h-[136px] w-[200px] rounded-xl bg-bg-100 p-4 shadow-[var(--line)]",
        "data-[selected=true]:shadow-[0_0_0_1.5px_var(--accent),0_0_0_6px_var(--accent-ring)]",
      )}
    >
      <div className="flex items-center gap-2.5 text-[15px] leading-5 font-medium whitespace-nowrap">
        <span
          aria-hidden="true"
          className={cn(
            "grid size-7 flex-none place-items-center rounded-[7px] bg-gray-100 font-mono text-[13px] text-gray-900 shadow-[var(--line)]",
            "group-data-[hot=true]:bg-red-bg group-data-[hot=true]:text-red group-data-[hot=true]:shadow-[0_0_0_1px_var(--red-line)]",
          )}
        >
          {icon}
        </span>
        {label}
        {hot && (
          <span className="ml-auto rounded-sm bg-red-bg px-1.5 font-mono text-xs leading-[18px] text-red">
            HOT
          </span>
        )}
      </div>
      <div className="mt-2.5 font-mono text-[13px] leading-5 tabular-nums">
        {lines.map((l, i) => (
          // Lines are positional and recomputed each bucket; the index is the stable identity.
          // biome-ignore lint/suspicious/noArrayIndexKey: see above
          <div key={i} data-tone={l.tone} className={TONE[l.tone]}>
            {l.text}
          </div>
        ))}
        {pods && pods.length > 0 && (
          <div className="mt-1.5 flex flex-col gap-1 border-t border-gray-300 pt-1.5 text-xs">
            {pods.map((p) => {
              const t = podTone(p);
              const pct = Math.max(0, Math.min(100, Math.round(p.cpuPct)));
              return (
                <div
                  key={p.slot}
                  data-testid={`pod-${id}-${p.slot}`}
                  data-phase={p.phase}
                  className={cn("flex items-center gap-1.5", TONE[t])}
                >
                  <span className="min-w-9">pod-{p.slot}</span>
                  {p.phase === "ready" ? (
                    <>
                      <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-gray-200">
                        <span
                          className={cn("block h-full", POD_BAR[t])}
                          style={{ width: `${pct}%` }}
                        />
                      </span>
                      <span className="w-8 text-right">{pct}%</span>
                    </>
                  ) : (
                    <span className="ml-auto">{p.phase.replace("_", " ")}</span>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
      {/* Always mounted: edges anchor to the handles' measured bounds. Read-only just hides them. */}
      <Handle
        type="target"
        position={Position.Left}
        id="l"
        isConnectable={isConnectable}
        className={handle}
      />
      <Handle
        type="target"
        position={Position.Top}
        id="t"
        isConnectable={isConnectable}
        className={handle}
      />
      <Handle
        type="source"
        position={Position.Right}
        id="r"
        isConnectable={isConnectable}
        className={handle}
      />
      <Handle
        type="source"
        position={Position.Bottom}
        id="b"
        isConnectable={isConnectable}
        className={handle}
      />
    </div>
  );
});
