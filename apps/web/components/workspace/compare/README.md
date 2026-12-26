# workspace/compare

Compare 2 to 4 saved runs (labelled A to D).

- `compare-tab.tsx` - run picker and the table of differences (seed, scenario, engine, engine version, run length are flagged).
- `compare-charts.tsx` - overlaid time series (uPlot).

Logic is in `lib/workspace/compare.ts` and `sims/flashsale/ui/src/compare.ts`; selecting fewer than 2 or more than 4 runs throws. Tests: `test/compare-tab.test.tsx`, `test/compare.test.ts`.
