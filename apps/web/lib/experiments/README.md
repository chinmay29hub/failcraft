# lib/experiments

Parameter-sweep engine for the Experiments tab.

- `sweep.ts` - axis input validation and expansion: 1 or 2 axes, 2 to 20 steps each, at most 100 points; ranges spread evenly, enums in option order. Throws `SweepError` with a user-readable message.
- `pool.ts` - runs points on up to 4 workers (each has its own wasm instance); heavy scenarios run one point at a time. A finished point keeps only its numbers, not the whole summary.
- `store.ts` - zustand store for axes, progress and results; a new field drops the old draft.

UI is in `components/workspace/experiments/`. Tests: `test/experiments-sweep.test.ts`, `experiments-pool.test.ts`, `experiments-store.test.ts`.
