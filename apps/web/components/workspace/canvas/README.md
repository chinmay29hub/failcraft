# workspace/canvas

The design canvas.

- `canvas.tsx` - `@xyflow/react` graph; drag, connect, delete, keyboard shortcuts. Loaded lazily, so e2e waits for `.react-flow__node`.
- `flow-model.ts` - converts the design (boxes, links, layout) to and from React Flow nodes and edges.
- `smart-box-node.tsx` - node renderer for one box (live health/status).
- `add-box-menu.tsx` - menu of box kinds from the catalogue.
- `box-list.tsx` - accessible list alternative to the graph.
- `token-layer.tsx` - Pixi.js layer drawing sampled request tokens moving over the edges during a live exact run (frames from `@failcraft/engine-client`).

Tests: `test/canvas.test.tsx`, `test/flow-model.test.ts`, `test/token-layer.test.tsx`, `test/tokens.test.ts`.
