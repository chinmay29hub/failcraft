import type { BoxSpec, BucketSnapshot, Design, Role } from "@failcraft/schema-ts";
import {
  CATALOGUE,
  canConnect,
  type Line,
  linkKey,
  nodeLines,
  ROLE_LABEL,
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
};

export function toNodes(s: {
  doc: WorkspaceDoc;
  bucket?: BucketSnapshot;
  hot: Set<string>;
  selection: Selection;
  engine?: "exact" | "flow";
}): Node<BoxNodeData, "box">[] {
  const p = params(s.doc);
  return p.design.boxes.map((box) => {
    const { label, icon } = CATALOGUE[box.kind];
    const hot = s.hot.has(box.id);
    const incomingRoles: Role[] = p.design.links.filter((l) => l.to === box.id).map((l) => l.role);
    return {
      id: box.id,
      type: "box",
      position: s.doc.layout[box.id] ?? { x: 0, y: 0 },
      ariaLabel: `${label} ${box.id}`,
      selected: s.selection?.kind === "box" && s.selection.id === box.id,
      data: {
        box,
        label,
        icon,
        hot,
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

export function toEdges(design: Design, hot: Set<string>, selection: Selection): Edge[] {
  return design.links.map((l) => {
    const key = linkKey(l);
    const selected = selection?.kind === "link" && selection.key === key;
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

/** The store, not React Flow, owns nodes: translate its changes into store actions. */
export function routeNodeChanges(store: StoreApi<WorkspaceState>, changes: NodeChange[]): void {
  const s = store.getState();
  for (const c of changes) {
    if (c.type === "position" && c.position) s.moveBox(c.id, c.position);
    else if (c.type === "remove") s.removeBox(c.id);
    else if (c.type === "select") deselectAware(store, { kind: "box", id: c.id }, c.selected);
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
  const r =
    fromHandleType === "target" ? canConnect(design, to, from) : canConnect(design, from, to);
  return r.ok ? null : r.reason;
}
