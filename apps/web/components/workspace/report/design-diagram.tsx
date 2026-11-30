import type { Design } from "@failcraft/schema-ts";
import { autoLayout, CATALOGUE, ROLE_LABEL } from "@failcraft/sim-flashsale-ui";
import { useId } from "react";
import type { Layout } from "@/lib/workspace/doc";

const BOX_W = 200;
const BOX_H = 72;
const PAD = 24;

/** A static SVG of the design: it prints sharp and needs no canvas. */
export function DesignDiagram({ design, layout }: { design: Design; layout: Layout }) {
  const marker = useId();
  // Boxes the layout lacks get auto-layout positions, as `withLayout` does.
  const auto = design.boxes.some((b) => !(b.id in layout)) ? autoLayout(design) : {};
  const raw = new Map(design.boxes.map((b) => [b.id, layout[b.id] ?? auto[b.id]]));
  const xs = [...raw.values()].map((p) => p.x);
  const ys = [...raw.values()].map((p) => p.y);
  const [minX, minY] = xs.length ? [Math.min(...xs), Math.min(...ys)] : [0, 0];
  const width = (xs.length ? Math.max(...xs) - minX + BOX_W : 0) + 2 * PAD;
  const height = (ys.length ? Math.max(...ys) - minY + BOX_H : 0) + 2 * PAD;
  const at = (id: string) => {
    const p = raw.get(id);
    return p && { x: p.x - minX + PAD, y: p.y - minY + PAD };
  };

  return (
    <figure className="m-0 break-inside-avoid overflow-x-auto">
      <svg
        role="img"
        aria-label={`Design diagram: ${design.boxes.length} boxes, ${design.links.length} links`}
        viewBox={`0 0 ${width} ${height}`}
        width="100%"
        style={{ maxWidth: width }}
      >
        <defs>
          <marker
            id={marker}
            viewBox="0 0 10 10"
            refX={10}
            refY={5}
            markerWidth={8}
            markerHeight={8}
            orient="auto"
          >
            <path d="M0,0 L10,5 L0,10 z" fill="var(--gray-500)" />
          </marker>
        </defs>
        {design.links.map((l) => {
          const [a, b] = [at(l.from), at(l.to)];
          if (!a || !b) return null;
          const [sx, sy, tx, ty] = [a.x + BOX_W, a.y + BOX_H / 2, b.x, b.y + BOX_H / 2];
          const mx = (sx + tx) / 2;
          // Links with the same ends (roles differ) fan out 24px apart so their labels don't overprint.
          const same = design.links.filter((m) => m.from === l.from && m.to === l.to);
          const off = (same.indexOf(l) - (same.length - 1) / 2) * 24;
          const key = `${l.from}->${l.to}:${l.role}`;
          return (
            <g key={key}>
              <path
                data-link={key}
                d={`M${sx},${sy} C${mx},${sy + off} ${mx},${ty + off} ${tx},${ty}`}
                fill="none"
                stroke="var(--gray-500)"
                strokeWidth={1.5}
                markerEnd={`url(#${marker})`}
              />
              <text
                x={mx}
                y={(sy + ty) / 2 - 6 + off}
                textAnchor="middle"
                fontSize={12}
                fill="var(--gray-900)"
                stroke="var(--page)"
                strokeWidth={4}
                paintOrder="stroke"
              >
                {ROLE_LABEL[l.role]}
              </text>
            </g>
          );
        })}
        {design.boxes.map((box) => {
          const p = at(box.id);
          if (!p) return null;
          return (
            <g key={box.id} data-box={box.id}>
              <rect
                x={p.x}
                y={p.y}
                width={BOX_W}
                height={BOX_H}
                rx={12}
                fill="var(--bg-100)"
                stroke="var(--gray-500)"
                strokeWidth={1}
              />
              <text
                x={p.x + 16}
                y={p.y + 30}
                fontSize={13}
                className="font-mono"
                fill="var(--gray-1000)"
              >
                {box.id}
              </text>
              <text x={p.x + 16} y={p.y + 52} fontSize={12} fill="var(--gray-900)">
                {CATALOGUE[box.kind].label}
              </text>
            </g>
          );
        })}
      </svg>
    </figure>
  );
}
