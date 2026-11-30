"use client";

import { useState } from "react";
import { linear, niceDomain, yTicks } from "@/lib/charts/scale";
import { Axes, ChartFrame, PAD, PLOT_W, tickText, W } from "./frame";

const H = 260;
const PLOT_H = H - PAD.top - PAD.bottom;

export function LineChart({
  title,
  caption,
  xLabel,
  yLabel,
  points,
  formatX,
  formatY,
  markers,
}: {
  title: string;
  caption?: string;
  xLabel: string;
  yLabel: string;
  points: { x: number; y: number | null }[];
  formatX: (v: number) => string;
  formatY: (v: number) => string;
  markers?: boolean;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const ys = points.flatMap((p) => (p.y === null ? [] : [p.y]));
  const [y0, y1] = ys.length ? niceDomain(Math.min(...ys), Math.max(...ys)) : [0, 1];
  const y = linear([y0, y1], [PAD.top + PLOT_H, PAD.top]);
  const xs = points.map((p) => p.x);
  const x = linear([Math.min(...xs), Math.max(...xs)], [PAD.left, PAD.left + PLOT_W]);
  const px = points.map((p) => x(p.x));
  const d = points
    .map((p, i) =>
      p.y === null ? "" : `${i > 0 && points[i - 1].y !== null ? "L" : "M"}${px[i]},${y(p.y)}`,
    )
    .join("");
  // One label per point up to 8, then every n-th so labels never collide.
  const every = Math.ceil(points.length / 8);
  const cur = hover === null ? null : points[hover];
  return (
    <ChartFrame
      title={title}
      caption={caption}
      tooltip={
        cur ? `${formatX(cur.x)} · ${cur.y === null ? "— no result" : formatY(cur.y)}` : null
      }
      tooltipAt={
        hover === null
          ? undefined
          : { x: (px[hover] / W) * 100, y: (((cur?.y == null ? PAD.top : y(cur.y)) - 6) / H) * 100 }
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
        <g fontSize={12} fill="var(--gray-900)">
          {points.map((p, i) =>
            i % every === 0 ? (
              <text
                key={p.x}
                x={px[i]}
                y={PAD.top + PLOT_H + 18}
                textAnchor="middle"
                className={tickText}
              >
                {formatX(p.x)}
              </text>
            ) : null,
          )}
        </g>
        <path data-series d={d} fill="none" stroke="var(--series-1)" strokeWidth={2} />
        {markers &&
          points.map((p, i) =>
            p.y === null ? null : (
              <circle key={p.x} cx={px[i]} cy={y(p.y)} r={4} fill="var(--series-1)" />
            ),
          )}
        {hover !== null && (
          <line
            x1={px[hover]}
            x2={px[hover]}
            y1={PAD.top}
            y2={PAD.top + PLOT_H}
            stroke="var(--gray-700)"
            strokeWidth={1}
          />
        )}
        {points.map((p, i) => {
          const left = i === 0 ? PAD.left : (px[i - 1] + px[i]) / 2;
          const right = i === points.length - 1 ? PAD.left + PLOT_W : (px[i] + px[i + 1]) / 2;
          return (
            <rect
              key={p.x}
              data-hit
              x={left}
              y={PAD.top}
              width={right - left}
              height={PLOT_H}
              fill="transparent"
              onPointerEnter={() => setHover(i)}
              onPointerLeave={() => setHover(null)}
            />
          );
        })}
      </svg>
    </ChartFrame>
  );
}
