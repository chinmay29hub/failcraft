import { linkKey, newBox } from "@failcraft/sim-flashsale-ui";
import { expect, test } from "vitest";
import {
  connectEndNotice,
  routeEdgeChanges,
  routeNodeChanges,
  syncBots,
  toEdges,
  toNodes,
} from "@/components/workspace/canvas/flow-model";
import { params } from "@/lib/workspace/load";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, presetDoc } from "./fixtures";

const doc = presetDoc();
const pg = boxId(doc, "postgres");
const co = boxId(doc, "checkout");
const buyers = boxId(doc, "buyers");

test("toNodes maps boxes to positioned, labelled box nodes", () => {
  const n = toNodes({ doc, hot: new Set(), selection: null });
  expect(n).toHaveLength(params(doc).design.boxes.length);
  expect(n.find((x) => x.id === pg)).toMatchObject({
    type: "box",
    position: doc.layout[pg],
    ariaLabel: `Postgres ${pg}`,
    selected: false,
    data: { label: "Postgres", icon: "P", hot: false },
  });
});

test("toNodes flags hot boxes, the selection and the lines", () => {
  const n = toNodes({ doc, hot: new Set([pg]), selection: { kind: "box", id: co } });
  expect(n.find((x) => x.id === pg)?.data.hot).toBe(true);
  expect(n.find((x) => x.id === co)?.selected).toBe(true);
  expect(n.find((x) => x.id === buyers)?.data.lines.length).toBeGreaterThan(0);
});

test("toEdges marks links into hot boxes and names the role", () => {
  const e = toEdges(params(doc).design, new Set([pg]), null).find((x) => x.target === pg);
  expect(e).toBeDefined();
  expect(e?.className).toBe("fc-edge hot");
  expect(e?.type).toBe("smoothstep");
  expect(e?.ariaLabel).toBe(`${co} to ${pg}, stock store link`);
  expect(e?.label).toBeUndefined();
});

test("toEdges labels only the selected link", () => {
  const design = params(doc).design;
  const key = `${co}->${pg}:stock_store`;
  const edges = toEdges(design, new Set(), { kind: "link", key });
  expect(edges.filter((e) => e.label !== undefined).map((e) => e.id)).toEqual([key]);
  expect(edges.find((e) => e.id === key)).toMatchObject({ label: "stock store", selected: true });
  expect(edges.find((e) => e.id === key)?.className).toBe("fc-edge");
});

test("routeNodeChanges maps remove, position and select", () => {
  const s = createWorkspaceStore(presetDoc());
  routeNodeChanges(s, [{ type: "position", id: pg, position: { x: 11, y: 22 } }]);
  expect(s.getState().doc.layout[pg]).toEqual({ x: 11, y: 22 });
  expect(params(s.getState().doc)).toEqual(params(doc));

  routeNodeChanges(s, [{ type: "position", id: pg, dragging: false }]);
  expect(s.getState().doc.layout[pg]).toEqual({ x: 11, y: 22 });

  routeNodeChanges(s, [{ type: "select", id: co, selected: true }]);
  expect(s.getState().selection).toEqual({ kind: "box", id: co });
  routeNodeChanges(s, [{ type: "select", id: co, selected: false }]);
  expect(s.getState().selection).toBeNull();

  routeNodeChanges(s, [{ type: "remove", id: pg }]);
  const d = params(s.getState().doc).design;
  expect(d.boxes.some((b) => b.id === pg)).toBe(false);
  expect(d.links.some((l) => l.to === pg)).toBe(false);
});

test("routeNodeChanges keeps a newer selection when an older box is deselected", () => {
  const s = createWorkspaceStore(presetDoc());
  routeNodeChanges(s, [
    { type: "select", id: co, selected: true },
    { type: "select", id: pg, selected: false },
  ]);
  expect(s.getState().selection).toEqual({ kind: "box", id: co });
});

test("routeEdgeChanges maps remove and select", () => {
  const s = createWorkspaceStore(presetDoc());
  const key = `${co}->${pg}:stock_store`;
  routeEdgeChanges(s, [{ type: "select", id: key, selected: true }]);
  expect(s.getState().selection).toEqual({ kind: "link", key });
  routeEdgeChanges(s, [{ type: "remove", id: key }]);
  expect(params(s.getState().doc).design.links.some((l) => linkKey(l) === key)).toBe(false);
  expect(s.getState().selection).toBeNull();
});

test("connectEndNotice explains an invalid drop and stays quiet otherwise", () => {
  const design = params(doc).design;
  expect(connectEndNotice(design, pg, buyers, false)).toMatch(/Postgres has no outgoing links/);
  expect(connectEndNotice(design, pg, buyers, true)).toBeNull();
  expect(connectEndNotice(design, pg, buyers, null)).toBeNull();
});

test("connectEndNotice reads a drag from a target handle in the real link direction", () => {
  const design = params(doc).design;
  // Dragging from buyers' target handle onto Postgres makes the link postgres -> buyers.
  expect(connectEndNotice(design, buyers, pg, false, "target")).toMatch(
    /Postgres has no outgoing links/,
  );
  // Same pair as a source-handle drag is the opposite link, so the reason differs.
  expect(connectEndNotice(design, buyers, pg, false, "source")).not.toMatch(
    /Postgres has no outgoing links/,
  );
});

test("toNodes attaches pod rows on deployment nodes and connectEndNotice resolves grouped targets", () => {
  const k8s = presetDoc("16-k8s-liveness-db");
  const bucket = {
    start_ns: 0,
    end_ns: 1e8,
    counters: {},
    histograms: {},
    gauges: {
      'pod_phase{box="dep",pod="0"}': 4,
      'pod_cpu_pct{box="dep",pod="0"}': 64,
      'pod_phase{box="dep",pod="1"}': 6,
    },
  };
  const nodes = toNodes({ doc: k8s, bucket, hot: new Set(), selection: null });
  expect(nodes.find((n) => n.id === "dep")?.data.pods).toEqual([
    { slot: 0, phase: "ready", cpuPct: 64 },
    { slot: 1, phase: "backoff", cpuPct: 0 },
  ]);
  expect(nodes.find((n) => n.id === "checkout")?.data.managedBy).toBe("dep");

  const d = params(k8s).design;
  const withHpa = {
    ...d,
    boxes: [...d.boxes, { ...newBox("autoscaler", new Set()), id: "hpa" }],
  };
  expect(connectEndNotice(withHpa, "hpa", "checkout", false)).toBeNull();
});

test("freeSpot moves a new box off the ones already there", async () => {
  const { freeSpot } = await import("@/components/workspace/canvas/flow-model");
  const at = { x: 40, y: 40 };
  expect(freeSpot({}, at)).toEqual(at);
  const p = freeSpot({ a: { x: 40, y: 40 }, b: { x: 60, y: 200 } }, at);
  expect(Math.abs(p.y - 40) >= 160 || Math.abs(p.x - 40) >= 224).toBe(true);
  expect(Math.abs(p.y - 200) >= 160 || Math.abs(p.x - 60) >= 224).toBe(true);
});

test("syncBots seeds scenario.bots with the first Bots box and drops it with the last", () => {
  const store = createWorkspaceStore(presetDoc());
  const bots = () => params(store.getState().doc).scenario.bots;
  expect(bots() ?? null).toBeNull();
  const id = store.getState().addBox("bots", { x: 0, y: 0 });
  syncBots(store);
  expect(bots()?.count).toBeGreaterThan(0);
  store.getState().removeBox(id);
  syncBots(store);
  expect(bots() ?? null).toBeNull();
});

test("pickedAfter accumulates selects and drops deselected and removed ids", async () => {
  const { pickedAfter } = await import("@/components/workspace/canvas/flow-model");
  const a = pickedAfter(
    new Set(),
    [
      { type: "select", id: "a", selected: true },
      { type: "select", id: "b", selected: true },
    ],
    "n",
  );
  expect([...a]).toEqual(["n:a", "n:b"]);
  const b = pickedAfter(
    a,
    [
      { type: "select", id: "a", selected: false },
      { type: "remove", id: "b" },
    ],
    "n",
  );
  expect(b.size).toBe(0);
});

test("flavorConflicts resets an isolation or strategy the new flavour lacks", async () => {
  const { flavorConflicts } = await import("@/components/workspace/inspector/flavor-conflicts");
  const { withKind } = await import("@/components/workspace/inspector/faults-section");
  const dsql = {
    kind: "distributed_sql",
    id: "d",
    flavor: { kind: "yugabyte" },
    isolation: "serializable",
    strategy: { kind: "naive_rmw" },
  };
  const r = flavorConflicts(dsql as never, { kind: "tidb" });
  expect(r.fixes[0]).toEqual(["isolation", "read_committed"]);
  expect(r.notes[0]).toBe("Isolation reset to read committed: TiDB doesn't support serializable.");
  const kv = { kind: "cache_kv", id: "k", flavor: "valkey", strategy: { kind: "lua_reservation" } };
  expect(flavorConflicts(kv as never, "memcached").fixes[0][0]).toBe("strategy");
  expect(flavorConflicts(kv as never, "redis").fixes).toEqual([]);
  // A kind change keeps a target that kind can hit, else moves to its first valid role.
  const f = { at_ms: 1, target: "order_store", kind: { kind: "down", duration_ms: 1 } } as never;
  expect(withKind(f, "latency").target).toBe("order_store");
  expect(withKind(f, "failover").target).toBe("stock_store");
});

test("routeNodeChanges: a drop without position ends the drag's undo step", () => {
  const s = createWorkspaceStore(presetDoc());
  const n = s.getState().past.length;
  const drag = (dragging: boolean, x?: number) =>
    routeNodeChanges(s, [
      { type: "position", id: pg, dragging, ...(x !== undefined && { position: { x, y: 0 } }) },
    ]);
  drag(true, 1);
  drag(true, 2);
  drag(false);
  drag(true, 3);
  drag(false);
  expect(s.getState().past.length).toBe(n + 2);
});
