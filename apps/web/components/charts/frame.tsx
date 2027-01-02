import type { ReactNode } from "react";
import type { yTicks } from "@/lib/charts/scale";
import { cn } from "@/lib/utils";

/** Fixed drawing width; every chart scales to its container with `width="100%"`. */
export const W = 640;
export const PAD = { left: 64, right: 12, top: 12, bottom: 48 };
export const PLOT_W = W - PAD.left - PAD.right;

/** `tooltipAt` is a percentage of the figure's plot box (0–100), so it follows the scaled SVG. */
export function ChartFrame({
  title,
  caption,
  children,
  tooltip,
  tooltipAt,
}: {
  title: string;
  caption?: string;
  children: ReactNode;
  tooltip: string | null;
  tooltipAt?: { x: number; y: number };
}) {
  return (
    <figure className="m-0 grid min-w-0 gap-2">
      <h3 className="text-sm font-medium text-gray-1000">{title}</h3>
      <div className="overflow-x-auto sm:overflow-visible">
        <div className="relative min-w-[640px] sm:min-w-0">
          {children}
          {tooltip !== null && (
            <div
              role="tooltip"
              className="pointer-events-none absolute -translate-x-1/2 -translate-y-full whitespace-nowrap rounded-md bg-bg-100 px-2 py-1 font-mono text-xs tabular-nums text-gray-1000 shadow-[var(--line)]"
              style={{ left: `${tooltipAt?.x ?? 50}%`, top: `${tooltipAt?.y ?? 0}%` }}
            >
              {tooltip}
            </div>
          )}
        </div>
      </div>
      {caption && <figcaption className="text-xs text-gray-900">{caption}</figcaption>}
    </figure>
  );
}

export const tickText = cn("font-mono tabular-nums");

/** Y gridlines, tick labels and the two axis titles, shared by Line and Bar. */
export function Axes({
  height,
  ticks,
  y,
  format,
  xLabel,
  yLabel,
}: {
  height: number;
  ticks: ReturnType<typeof yTicks>;
  y: (v: number) => number;
  format: (v: number) => string;
  xLabel: string;
  yLabel: string;
}) {
  const mid = PAD.top + (height - PAD.top - PAD.bottom) / 2;
  return (
    <g fontSize={12} fill="var(--gray-900)">
      {ticks.map((t) => (
        <g key={t}>
          <line
            x1={PAD.left}
            x2={W - PAD.right}
            y1={y(t)}
            y2={y(t)}
            stroke="var(--gray-300)"
            strokeWidth={1}
          />
          <text
            x={PAD.left - 8}
            y={y(t)}
            textAnchor="end"
            dominantBaseline="middle"
            className={tickText}
          >
            {format(t)}
          </text>
        </g>
      ))}
      <text x={12} y={mid} textAnchor="middle" transform={`rotate(-90 12 ${mid})`}>
        {yLabel}
      </text>
      <text x={PAD.left + PLOT_W / 2} y={height - 6} textAnchor="middle">
        {xLabel}
      </text>
    </g>
  );
}
