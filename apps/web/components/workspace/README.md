# components/workspace

The workspace UI at `/sim/flashsale/`: design a system on a canvas, run it, inspect results, compare runs, sweep parameters, write a report.

## Top-level files

- `workspace.tsx`, `workspace-provider.tsx` - shell, tabs and the provider that creates the store and run controller (`../../lib/workspace/`).
- `title-row.tsx`, `breadcrumb.tsx`, `engine-switch.tsx` (exact vs flow engine), `seed-control.tsx` - header controls.
- `runs-tab.tsx`, `calibration-tab.tsx`, `tab-skeleton.tsx` - runs list and calibration profile tabs.
- `designs-dialog.tsx`, `share-dialog.tsx`, `embed-snippet.tsx`, `import-button.tsx`, `confirm.tsx`, `guide.tsx` - saved designs, sharing, import, confirmations, first-run guide.

## Subfolders

- `canvas/` - React Flow graph, box list, token animation. `inspector/` - schema-driven box editor.
- `results/` - stat cards, timeline, checks, events. `compare/` - side-by-side runs.
- `experiments/` - parameter sweeps. `report/` - Markdown/diagram report.

## Notes

- State lives in a zustand store (`lib/workspace/store.ts`); components should read it, not duplicate it.
- The run request is the exact engine input; `layout` and `name` in the document never reach the engine.
- Tests: `test/workspace-*.test.tsx`, `test/title-row.test.tsx`, `test/runs-tab.test.tsx`, `test/designs-dialog.test.tsx`, ...; e2e: `e2e/workspace.spec.ts`, `e2e/shell.spec.ts`.
