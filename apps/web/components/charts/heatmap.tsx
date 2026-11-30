"use client";

import { useState } from "react";
import { seqStep } from "@/lib/charts/scale";
import { ChartFrame, PAD, tickText, W } from "./frame";

const ROW_H = 32;
const GAP = 2;
const LEFT = 104;
const TOP = PAD.top;
const BOTTOM = PAD.bottom;

export function Heatmap({
  title,
  caption,
  xLabel,
  yLabel,
  cols,
  rows,
  cells,
  format,
}: {
  title: string;
  caption?: string;
  xLabel: string;
  yLabel: string;
  cols: string[];
  rows: string[];
  cells: (number | null)[][];
  format: (v: number) => string;
}) {
  const [hover, setHover] = useState<[number, number] | null>(null);
  const vs = cells.flat().flatMap((v) => (v === null ? [] : [v]));
  const [min, max] = vs.length ? [Math.min(...vs), Math.max(...vs)] : [0, 0];
  const H = TOP + rows.length * ROW_H + BOTTOM;
  const cw = (W - LEFT - PAD.right) / cols.length;
  const showValues = cols.length <= 10;
  const v = hover ? cells[hover[0]][hover[1]] : null;
  return (
    <ChartFrame
      title={title}
      caption={caption}
      tooltip={
        hover
          ? `${rows[hover[0]]} · ${cols[hover[1]]} · ${v === null ? "— no result" : format(v)}`
          : null
      }
      tooltipAt={
        hover
          ? {
              x: ((LEFT + (hover[1] + 0.5) * cw) / W) * 100,
              y: ((TOP + hover[0] * ROW_H) / H) * 100,
            }
          : undefined
      }
    >
      <svg viewBox={`0 0 ${W} ${H}`} width="100%" role="img" aria-label={title}>
        <g fontSize={12} fill="var(--gray-900)">
          {rows.map((r, i) => (
            <text
              key={r}
              x={LEFT - 8}
              y={TOP + i * ROW_H + ROW_H / 2}
              textAnchor="end"
              dominantBaseline="middle"
            >
              {r}
            </text>
          ))}
          {cols.map((c, j) => (
            <text
              key={c}
              x={LEFT + (j + 0.5) * cw}
              y={TOP + rows.length * ROW_H + 18}
              textAnchor="middle"
            >
              {c}
            </text>
          ))}
          <text
            x={12}
            y={TOP + (rows.length * ROW_H) / 2}
            textAnchor="middle"
            transform={`rotate(-90 12 ${TOP + (rows.length * ROW_H) / 2})`}
          >
            {yLabel}
          </text>
          <text x={LEFT + (cols.length * cw) / 2} y={H - 6} textAnchor="middle">
            {xLabel}
          </text>
        </g>
        {rows.map((r, i) =>
          cols.map((c, j) => {
            const val = cells[i][j];
            const step = val === null ? 0 : seqStep(val, min, max);
            const x = LEFT + j * cw + GAP / 2;
            const y = TOP + i * ROW_H + GAP / 2;
            return (
              <g key={`${r}/${c}`}>
                <rect
                  data-cell
                  x={x}
                  y={y}
                  width={cw - GAP}
                  height={ROW_H - GAP}
                  fill={val === null ? "var(--gray-200)" : `var(--seq-${step})`}
                  onPointerEnter={() => setHover([i, j])}
                  onPointerLeave={() => setHover(null)}
                />
                {showValues && (
                  <text
                    x={x + (cw - GAP) / 2}
                    y={y + (ROW_H - GAP) / 2}
                    textAnchor="middle"
                    dominantBaseline="middle"
                    fontSize={12}
                    className={tickText}
                    pointerEvents="none"
                    fill={val === null || step < 4 ? "var(--seq-ink-lo)" : "var(--seq-ink-hi)"}
                  >
                    {val === null ? "—" : format(val)}
                  </text>
                )}
              </g>
            );
          }),
        )}
      </svg>
      <div className="mt-2 flex items-center gap-2 font-mono text-xs tabular-nums text-gray-900">
        <span>{format(min)}</span>
        {[1, 2, 3, 4, 5, 6, 7].map((s) => (
          <span
            key={s}
            aria-hidden="true"
            className="h-3 w-6"
            style={{ background: `var(--seq-${s})` }}
          />
        ))}
        <span>{format(max)}</span>
      </div>
    </ChartFrame>
  );
}
