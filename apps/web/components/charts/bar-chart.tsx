"use client";

import { useState } from "react";
import { linear, niceDomain, yTicks } from "@/lib/charts/scale";
import { Axes, ChartFrame, PAD, PLOT_W, W } from "./frame";

const H = 260;
const PLOT_H = H - PAD.top - PAD.bottom;
const R = 4;

/** A bar from the zero line to `top`, rounded at the free end only. */
function barPath(x: number, w: number, base: number, top: number): string {
  const h = Math.abs(top - base);
  const r = Math.min(R, w / 2, h);
  const s = top <= base ? 1 : -1; // 1 = grows upward
  return (
    `M${x},${base}V${top + s * r}Q${x},${top} ${x + r},${top}H${x + w - r}` +
    `Q${x + w},${top} ${x + w},${top + s * r}V${base}Z`
  );
}

export function BarChart({
  title,
  caption,
  xLabel,
  yLabel,
  bars,
  formatY,
}: {
  title: string;
  caption?: string;
  xLabel: string;
  yLabel: string;
  bars: { label: string; value: number | null }[];
  formatY: (v: number) => string;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const vs = bars.flatMap((b) => (b.value === null ? [] : [b.value]));
  const [y0, y1] = vs.length ? niceDomain(Math.min(0, ...vs), Math.max(0, ...vs)) : [0, 1];
  const y = linear([y0, y1], [PAD.top + PLOT_H, PAD.top]);
  const band = PLOT_W / bars.length;
  const cur = hover === null ? null : bars[hover];
  return (
    <ChartFrame
      title={title}
      caption={caption}
      tooltip={
        cur ? `${cur.label} · ${cur.value === null ? "— no result" : formatY(cur.value)}` : null
      }
      tooltipAt={
        hover === null
          ? undefined
          : {
              x: ((PAD.left + (hover + 0.5) * band) / W) * 100,
              y: (((cur?.value == null ? y(0) : y(cur.value)) - 6) / H) * 100,
            }
      }
    >
      <svg viewBox={`0 0 ${W} ${H}`} width="100%" role="img" aria-label={title}>
        <Axes
          height={H}
          ticks={yTicks(y0, y1)}
          y={y}
          format={formatY}
          xLabel={xLabel}
          yLabel={yLabel}
        />
        <line
          x1={PAD.left}
          x2={W - PAD.right}
          y1={y(0)}
          y2={y(0)}
          stroke="var(--gray-700)"
          strokeWidth={1}
        />
        {bars.map((b, i) => {
          const cx = PAD.left + (i + 0.5) * band;
          return (
            <g key={b.label} fontSize={12} fill="var(--gray-900)">
              {b.value === null ? (
                <text x={cx} y={y(0) - 4} textAnchor="middle">
                  —
                </text>
              ) : (
                <path
                  data-bar
                  d={barPath(PAD.left + i * band + 1, band - 2, y(0), y(b.value))}
                  fill="var(--series-1)"
                />
              )}
              <text x={cx} y={PAD.top + PLOT_H + 18} textAnchor="middle">
                {b.label}
              </text>
            </g>
          );
        })}
        {bars.map((b, i) => (
          <rect
            key={b.label}
            data-hit
            x={PAD.left + i * band}
            y={PAD.top}
            width={band}
            height={PLOT_H}
            fill="transparent"
            onPointerEnter={() => setHover(i)}
            onPointerLeave={() => setHover(null)}
          />
        ))}
      </svg>
    </ChartFrame>
  );
}
