import type { Design } from "@failcraft/schema-ts";

/** Layer = longest path from a source; x by layer, y by row in design order. */
export function autoLayout(d: Design): Record<string, { x: number; y: number }> {
  const layer = new Map(d.boxes.map((b) => [b.id, 0]));
  const links = d.links.filter((l) => layer.has(l.from) && layer.has(l.to));
  // Bounded relaxation: a cycle cannot loop forever.
  for (let i = 0; i < d.boxes.length; i++) {
    for (const l of links) {
      const next = (layer.get(l.from) ?? 0) + 1;
      if (next > (layer.get(l.to) ?? 0)) layer.set(l.to, next);
    }
  }
  const rows = new Map<number, number>();
  const pos: Record<string, { x: number; y: number }> = {};
  for (const b of d.boxes) {
    const x = layer.get(b.id) ?? 0;
    const row = rows.get(x) ?? 0;
    rows.set(x, row + 1);
    pos[b.id] = { x: 40 + x * 280, y: 40 + row * 200 };
  }
  return pos;
}
