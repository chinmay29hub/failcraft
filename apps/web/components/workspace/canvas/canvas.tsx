"use client";

import "@xyflow/react/dist/base.css";
import {
  type BoxKind,
  bucketAt,
  canConnect,
  fmtCount,
  hotBoxes,
  resolveConnectTarget,
} from "@failcraft/sim-flashsale-ui";
import {
  Background,
  BackgroundVariant,
  type Connection,
  type Edge,
  type EdgeChange,
  type FinalConnectionState,
  type Node,
  type NodeChange,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  useViewport,
} from "@xyflow/react";
import { Maximize, Minus, Plus } from "lucide-react";
import dynamic from "next/dynamic";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { useMediaQuery } from "@/lib/use-media";
import { params } from "@/lib/workspace/load";
import { AddBoxMenu } from "./add-box-menu";
import {
  type BoxNodeData,
  connectEndNotice,
  freeSpot,
  pickedAfter,
  routeEdgeChanges,
  routeNodeChanges,
  syncBots,
  toEdges,
  toNodes,
} from "./flow-model";
import { SmartBoxNode } from "./smart-box-node";

// PixiJS stays out of the page's initial JS.
const TokenLayer = dynamic(() => import("./token-layer"), { ssr: false });

const nodeTypes = { box: SmartBoxNode };
const DELETE_KEYS = ["Backspace", "Delete"];
const MULTI_KEYS = ["Shift", "Meta", "Control"]; // shift-drag on the pane is the marquee
const MIN_ZOOM = 0.25;
const MAX_ZOOM = 2;
const NODE_W = 200;
const NODE_H = 136;
type Size = { width: number; height: number };

/**
 * Until React Flow has measured a node (always, in jsdom), edges anchor to these handle
 * positions. A measured node drops them so its real handle bounds are kept.
 */
const FALLBACK_HANDLES = [
  { id: "l", type: "target", position: Position.Left, x: 0, y: NODE_H / 2 },
  { id: "t", type: "target", position: Position.Top, x: NODE_W / 2, y: 0 },
  { id: "r", type: "source", position: Position.Right, x: NODE_W, y: NODE_H / 2 },
  { id: "b", type: "source", position: Position.Bottom, x: NODE_W / 2, y: NODE_H },
] as const;

const isMac = () => typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

// Fit to the graph, but not smaller than 60%: tiny boxes are unreadable.
const FIT = { minZoom: 0.6, maxZoom: 1, padding: 0.08 };

function Toolbar({
  editable,
  tokenWeight,
  onAdd,
  onLayout,
}: {
  editable: boolean;
  /** Requests per dot while the token layer is shown; undefined hides the legend. */
  tokenWeight?: number;
  onAdd(): void;
  onLayout(): void;
}) {
  const { zoomIn, zoomOut, fitView } = useReactFlow();
  const { zoom } = useViewport();
  return (
    <div className="flex h-[60px] flex-none items-center gap-2 border-b px-4">
      {editable && (
        <>
          <Button variant="outline" size="sm" onClick={onAdd}>
            <Plus aria-hidden="true" /> Add smart box
            <kbd className="font-mono text-xs text-gray-700">{isMac() ? "⌘K" : "Ctrl K"}</kbd>
          </Button>
          <Button variant="outline" size="sm" onClick={onLayout}>
            Auto layout
          </Button>
        </>
      )}
      <div className="flex-1" />
      <p className="mr-2 hidden items-center text-[13px] text-gray-900 sm:flex">
        <i aria-hidden="true" className="mr-1.5 inline-block size-2 rounded-full bg-red" />
        failing path
      </p>
      {tokenWeight !== undefined && (
        <p className="mr-2 hidden items-center text-[13px] text-gray-900 sm:flex">
          <i aria-hidden="true" className="mr-1.5 inline-block size-2 rounded-full bg-accent" />
          {tokenWeight > 1 ? `1 dot = ${fmtCount(tokenWeight)} requests` : "requests"}
        </p>
      )}
      <div className="flex items-center overflow-hidden rounded-md shadow-[var(--line)]">
        <Button
          variant="ghost"
          size="sm"
          className="rounded-none"
          aria-label="Zoom out"
          disabled={zoom <= MIN_ZOOM + 0.001}
          onClick={() => zoomOut()}
        >
          <Minus aria-hidden="true" />
        </Button>
        <span className="border-x px-3 font-mono text-sm leading-8 text-gray-900 tabular-nums">
          {Math.round(zoom * 100)}%
        </span>
        <Button
          variant="ghost"
          size="sm"
          className="rounded-none"
          aria-label="Zoom in"
          disabled={zoom >= MAX_ZOOM - 0.001}
          onClick={() => zoomIn()}
        >
          <Plus aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="sm"
          className="rounded-none border-l"
          aria-label="Fit view"
          onClick={() => fitView(FIT)}
        >
          <Maximize aria-hidden="true" />
        </Button>
      </div>
    </div>
  );
}

function CanvasInner() {
  const store = useWorkspaceStore();
  const editable = useMediaQuery("(min-width: 768px)");
  const doc = useWorkspace((s) => s.doc);
  const selection = useWorkspace((s) => s.selection);
  const parsed = useWorkspace((s) => s.run.parsed);
  const reducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");
  const hasTokens = useWorkspace((s) => s.run.tokens !== undefined);
  const tokenWeight = useWorkspace((s) => s.run.tokenWeight);
  // Decorative dots: the WebGL renderer (~115KB gz) is loaded once the page has settled, not in the first-load long tasks.
  const [settled, setSettled] = useState(false);
  useEffect(() => {
    if (!hasTokens) return;
    const t = setTimeout(() => setSettled(true), 2500);
    return () => clearTimeout(t);
  }, [hasTokens]);
  const showTokens = hasTokens && settled && !reducedMotion;
  // The legend describes dots on screen: only once the layer drew (WebGL) and the weight is known.
  const [layerReady, setLayerReady] = useState(false);
  const onLayerState = useCallback((s: string) => setLayerReady(s === "ready"), []);
  const bucket = useWorkspace((s) => s.run.buckets[bucketAt(s.run.buckets, s.playback.t_ns)]);
  const engine = useWorkspace((s) => (s.run.request ?? s.doc.request).engine);
  const { screenToFlowPosition } = useReactFlow();
  const [menuOpen, setMenuOpen] = useState(false);
  const [measured, setMeasured] = useState<Record<string, Size>>({});
  const area = useRef<HTMLDivElement>(null);
  // The store holds one selection (the inspector's); shift/ctrl/cmd-click and marquee add to this set.
  const [picked, setPicked] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    if (!selection) return;
    const k = selection.kind === "box" ? `n:${selection.id}` : `e:${selection.key}`;
    setPicked((p) => (p.has(k) ? p : new Set([k])));
  }, [selection]);

  const hot = useMemo(() => (parsed ? hotBoxes(parsed) : new Set<string>()), [parsed]);
  const design = params(doc).design;
  const nodes = useMemo(
    () =>
      toNodes({ doc, bucket, hot, selection, picked, engine }).map(
        (n): Node<BoxNodeData, "box"> =>
          measured[n.id]
            ? { ...n, measured: measured[n.id] }
            : { ...n, initialWidth: NODE_W, initialHeight: NODE_H, handles: [...FALLBACK_HANDLES] },
      ),
    [doc, bucket, hot, selection, picked, engine, measured],
  );
  const edges = useMemo(
    () => toEdges(design, hot, selection, picked),
    [design, hot, selection, picked],
  );

  const onNodesChange = useCallback(
    (changes: NodeChange<Node<BoxNodeData, "box">>[]) => {
      // React Flow forgets a node's size when the node object is replaced: keep it here.
      const sizes = changes.flatMap((c) =>
        c.type === "dimensions" && c.dimensions ? [[c.id, c.dimensions] as const] : [],
      );
      if (sizes.length > 0) setMeasured((m) => ({ ...m, ...Object.fromEntries(sizes) }));
      setPicked((p) => pickedAfter(p, changes, "n"));
      routeNodeChanges(store, changes);
    },
    [store],
  );
  const onEdgesChange = useCallback(
    (changes: EdgeChange[]) => {
      setPicked((p) => pickedAfter(p, changes, "e"));
      routeEdgeChanges(store, changes);
    },
    [store],
  );
  const currentDesign = useCallback(() => params(store.getState().doc).design, [store]);
  const isValidConnection = useCallback(
    (c: Connection | Edge) => {
      const d = currentDesign();
      return canConnect(d, c.source, resolveConnectTarget(d, c.source, c.target)).ok;
    },
    [currentDesign],
  );
  const onConnect = useCallback(
    (c: Connection) => {
      const d = currentDesign();
      store.getState().connect(c.source, resolveConnectTarget(d, c.source, c.target));
    },
    [store, currentDesign],
  );
  const onConnectEnd = useCallback(
    (e: MouseEvent | TouchEvent, st: FinalConnectionState) => {
      // A drop on a box's body, not one of its handles, connects nothing: say so.
      if (
        st.fromNode &&
        !st.toNode &&
        (e.target as Element | null)?.closest?.(".react-flow__node")
      ) {
        store.getState().setNotice({
          tone: "error",
          text: "Drop on a connection dot at the edge of a box, or use Connections in the inspector.",
        });
        return;
      }
      if (!st.fromNode || !st.toNode) return;
      const text = connectEndNotice(
        currentDesign(),
        st.fromNode.id,
        st.toNode.id,
        st.isValid,
        st.fromHandle?.type ?? null,
      );
      if (text) store.getState().setNotice({ tone: "error", text });
    },
    [store, currentDesign],
  );

  const addAtCentre = (kind: BoxKind) => {
    const r = area.current?.getBoundingClientRect();
    const at = screenToFlowPosition({
      x: (r?.left ?? 0) + (r?.width ?? 0) / 2,
      y: (r?.top ?? 0) + (r?.height ?? 0) / 2,
    });
    const free = freeSpot(store.getState().doc.layout, {
      x: at.x - NODE_W / 2,
      y: at.y - NODE_H / 2,
    });
    store.getState().addBox(kind, free);
    syncBots(store);
    // The new box is selected: bring its inspector into view when it is stacked below the canvas.
    requestAnimationFrame(() =>
      document.getElementById("inspector-panel")?.scrollIntoView?.({ block: "nearest" }),
    );
  };

  return (
    <div className="flex h-full min-w-0 flex-col">
      <Toolbar
        editable={editable}
        tokenWeight={showTokens && layerReady ? tokenWeight : undefined}
        onAdd={() => setMenuOpen(true)}
        onLayout={() => store.getState().autoLayout()}
      />
      <div
        ref={area}
        className="relative min-h-0 flex-1 [&_.react-flow__attribution]:!bg-transparent [&_.react-flow__attribution]:!px-1 [&_.react-flow__attribution]:!text-[10px] [&_.react-flow__attribution]:opacity-50"
      >
        <ReactFlow
          nodes={nodes}
          edges={edges}
          nodeTypes={nodeTypes}
          onNodesChange={onNodesChange}
          onEdgesChange={onEdgesChange}
          onConnect={onConnect}
          isValidConnection={isValidConnection}
          onConnectStart={() => store.getState().setNotice(null)}
          onConnectEnd={onConnectEnd}
          nodesFocusable
          edgesFocusable
          nodesDraggable={editable}
          nodesConnectable={editable}
          deleteKeyCode={editable ? DELETE_KEYS : null}
          multiSelectionKeyCode={MULTI_KEYS}
          // Plain scroll scrolls the page, not the canvas; ctrl/cmd-scroll and pinch still zoom.
          zoomOnScroll={false}
          panOnScroll={false}
          preventScrolling={false}
          // Read-only (mobile): no drag-pan/pinch, so vertical touch scrolls the page;
          // toolbar zoom/fit and tapping a box to inspect still work.
          panOnDrag={editable}
          zoomOnPinch={editable}
          fitView
          fitViewOptions={FIT}
          minZoom={MIN_ZOOM}
          maxZoom={MAX_ZOOM}
        >
          <Background variant={BackgroundVariant.Dots} gap={24} size={1} color="var(--gray-300)" />
        </ReactFlow>
        {showTokens && <TokenLayer onState={onLayerState} />}
        {!editable && (
          <p className="absolute top-3 right-4 left-4 z-10 rounded-md bg-bg-100 px-3 py-2 text-[13px] text-gray-900 shadow-[var(--line)]">
            Read-only: editing the design needs a wider screen. Switch strategy, run, or tap a box
            to inspect.
          </p>
        )}
      </div>
      {editable && <AddBoxMenu open={menuOpen} onOpenChange={setMenuOpen} onAdd={addAtCentre} />}
    </div>
  );
}

export default function Canvas() {
  return (
    <ReactFlowProvider>
      <CanvasInner />
    </ReactFlowProvider>
  );
}
