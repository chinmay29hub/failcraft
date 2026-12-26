# workspace/experiments

Parameter sweeps: run the same design over a range of one or two values and compare outcomes.

- `experiments-tab.tsx` - tab, run/cancel, progress.
- `axis-editor.tsx` - choose the field and values for an axis (ranges or enum options).
- `sweep-results.tsx` - result grid/heatmap.

Sweep planning is in `lib/experiments/` (`sweep.ts`, `pool.ts`, `store.ts`); each worker holds its own wasm instance, so at most 4 run in parallel, fewer for heavy scenarios. Tests: `test/experiments-*.test.*`; e2e: `e2e/experiments.spec.ts`.
