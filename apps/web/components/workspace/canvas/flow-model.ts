import type { BoxSpec, BucketSnapshot, Design, Role } from "@failcraft/schema-ts";
import {
  CATALOGUE,
  canConnect,
  deploymentOf,
  deploymentSlots,
  type Line,
  linkKey,
  nodeLines,
  type PodRow,
  podRows,
  ROLE_LABEL,
  resolveConnectTarget,
} from "@failcraft/sim-flashsale-ui";
import type { Edge, EdgeChange, Node, NodeChange } from "@xyflow/react";
import type { StoreApi } from "zustand/vanilla";
import type { WorkspaceDoc } from "@/lib/workspace/doc";
import { params } from "@/lib/workspace/load";
import type { Selection, WorkspaceState } from "@/lib/workspace/store";

export type BoxNodeData = {
  box: BoxSpec;
  label: string;
  icon: string;
  lines: Line[];
  hot: boolean;
  pods?: PodRow[];
  managedBy?: string;
};

export function toNodes(s: {
  doc: WorkspaceDoc;
  bucket?: BucketSnapshot;
  hot: Set<string>;
  selection: Selection;
  /** Extra multi-selected ids ("n:<box id>"), beyond the single store selection. */
  picked?: Set<string>;
  engine?: "exact" | "flow";
}): Node<BoxNodeData, "box">[] {
  const p = params(s.doc);
  return p.design.boxes.map((box) => {
    const { label, icon } = CATALOGUE[box.kind];
    const hot = s.hot.has(box.id);
    const incomingRoles: Role[] = p.design.links.filter((l) => l.to === box.id).map((l) => l.role);
    const pods =
      box.kind === "deployment" ? podRows(box.id, s.bucket, deploymentSlots(p, box.id)) : undefined;
    const managedBy = deploymentOf(p.design, box.id) ?? undefined;
    return {
      id: box.id,
      type: "box",
      position: s.doc.layout[box.id] ?? { x: 0, y: 0 },
      ariaLabel: `${label} ${box.id}`,
      selected:
        (s.selection?.kind === "box" && s.selection.id === box.id) ||
        !!s.picked?.has(`n:${box.id}`),
      data: {
        box,
        label,
        icon,
        hot,
        ...(pods && pods.length > 0 ? { pods } : {}),
        ...(managedBy ? { managedBy } : {}),
        lines: nodeLines(box, {
          params: p,
          bucket: s.bucket,
          hot,
          incomingRoles,
          engine: s.engine,
        }),
      },
    };
  });
}

export function toEdges(
  design: Design,
  hot: Set<string>,
  selection: Selection,
  picked?: Set<string>,
): Edge[] {
  return design.links.map((l) => {
    const key = linkKey(l);
    const selected =
      (selection?.kind === "link" && selection.key === key) || !!picked?.has(`e:${key}`);
    return {
      id: key,
      source: l.from,
      target: l.to,
      type: "smoothstep",
      className: `fc-edge${hot.has(l.to) ? " hot" : ""}`,
      ariaLabel: `${l.from} to ${l.to}, ${ROLE_LABEL[l.role]} link`,
      selected,
      ...(selected ? { label: ROLE_LABEL[l.role] } : {}),
    };
  });
}

/** The engine rejects a bots box without `scenario.bots` and the reverse, so the two move together. */
const DEFAULT_BOTS = {
  count: 20,
  accounts_per_bot: 25,
  arrival: { kind: "spike", window_ms: 1000 },
  attempts_per_account: 3,
  gap: { kind: "constant", ns: 50_000_000 },
  solve_prob: 0.3,
  adapt: true,
};

/** Seeds `scenario.bots` when a Bots box exists without it, and drops it once the last box is gone. */
export function syncBots(store: StoreApi<WorkspaceState>): void {
  const p = params(store.getState().doc);
  const has = p.design.boxes.some((b) => b.kind === "bots");
  if (has === (p.scenario.bots != null)) return;
  store
    .getState()
    .setRequestField(["params", "scenario", "bots"], has ? structuredClone(DEFAULT_BOTS) : null);
}

/** The multi-selection after a batch of select/remove changes; the store keeps only the last pick. */
export function pickedAfter(
  prev: Set<string>,
  changes: (NodeChange | EdgeChange)[],
  prefix: "n" | "e",
): Set<string> {
  const next = new Set(prev);
  for (const c of changes) {
    if (c.type === "select")
      c.selected ? next.add(`${prefix}:${c.id}`) : next.delete(`${prefix}:${c.id}`);
    else if (c.type === "remove") next.delete(`${prefix}:${c.id}`);
  }
  return next;
}

/** The store, not React Flow, owns nodes: translate its changes into store actions. */
export function routeNodeChanges(store: StoreApi<WorkspaceState>, changes: NodeChange[]): void {
  const s = store.getState();
  for (const c of changes) {
    if (c.type === "position") {
      if (c.position) s.moveBox(c.id, c.position, c.dragging);
      if (c.dragging === false) s.endDrag();
    } else if (c.type === "remove") {
      s.removeBox(c.id);
      syncBots(store);
    } else if (c.type === "select") deselectAware(store, { kind: "box", id: c.id }, c.selected);
  }
}

export function routeEdgeChanges(store: StoreApi<WorkspaceState>, changes: EdgeChange[]): void {
  const s = store.getState();
  for (const c of changes) {
    if (c.type === "remove") s.removeLink(c.id);
    else if (c.type === "select") deselectAware(store, { kind: "link", key: c.id }, c.selected);
  }
}

/** A deselect clears only that item, so "A off, B on" in one batch ends with B selected. */
function deselectAware(
  store: StoreApi<WorkspaceState>,
  item: NonNullable<Selection>,
  selected: boolean,
) {
  const { selection, select } = store.getState();
  if (selected) return select(item);
  const same =
    selection?.kind === item.kind &&
    (item.kind === "box"
      ? selection.kind === "box" && selection.id === item.id
      : selection.kind === "link" && selection.key === item.key);
  if (same) select(null);
}

/** Why a connection drop was refused (null when valid, or when it was not dropped on a box). */
export function connectEndNotice(
  design: Design,
  from: string,
  to: string,
  isValid: boolean | null,
  fromHandleType: "source" | "target" | null = "source",
): string | null {
  if (isValid !== false) return null;
  // A drag that starts on a target handle makes the connection run toNode -> fromNode.
  const [src, dst] = fromHandleType === "target" ? [to, from] : [from, to];
  const r = canConnect(design, src, resolveConnectTarget(design, src, dst));
  return r.ok ? null : r.reason;
}

/** The first spot at or below `at` that no box covers (boxes are 200x136; a 24px gap). */
export function freeSpot(
  layout: Record<string, { x: number; y: number }>,
  at: { x: number; y: number },
): { x: number; y: number } {
  const taken = Object.values(layout);
  const hit = (p: { x: number; y: number }) =>
    taken.some((o) => Math.abs(o.x - p.x) < 224 && Math.abs(o.y - p.y) < 160);
  const p = { ...at };
  // shortcut: bounded scan down then right, so a crowded canvas still returns a spot.
  for (let i = 0; i < 50 && hit(p); i++) {
    p.y += 160;
    if (i % 6 === 5) {
      p.x += 224;
      p.y = at.y;
    }
  }
  return p;
}
